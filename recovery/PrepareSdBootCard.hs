{-# LANGUAGE OverloadedStrings #-}
-- | Builds, checks and writes the SD-boot card of `SdBootCard` for one `//recovery:build-sd-ram-image` output.
module Main (main) where

import Control.Exception (SomeException, displayException, try)
import Control.Monad (forM_, unless, when)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as BL
import Data.List (isPrefixOf, nub, sort)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word32, Word64)
import qualified FujiAF.Host as H
import PlaybackJournal (JournalRecovery (..), PlaybackSample (..), StartupLayout (..), StartupSample (..), bindStartupLayout, playbackSeed, recoverJournal, startupSeed)
import Replacement.FixedImage.Record (BuildId (..))
import StartupJournal (StartupGeneration (..), StartupRecovery (..), loadJournalSites, startupJournal, startupRecoveryJson)
import SdBootCard
import SettingsCard (SettingsPlace (..), readSettingsPlace, renderSettingsCard, settingsFileName, slotBytes)
import System.Directory (canonicalizePath, doesPathExist)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath (takeFileName, (</>))
import System.IO (IOMode (ReadMode), hPutStrLn, stderr, withBinaryFile)
import System.Process (callProcess, readProcess)

usage :: String
usage = unlines
  [ "usage: prepare-sd-boot-card image SECTORS FFBOOT FFSYS OUTPUT [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-image [--settings] SECTORS FFBOOT FFSYS SLOTS OUTPUT [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-layout CARD_PREFIX"
  , "       prepare-sd-boot-card settings-layout CARD_PREFIX"
  , "       prepare-sd-boot-card journal-seed [startup] OUTPUT"
  , "       prepare-sd-boot-card journal-recover CARD_PREFIX"
  , "       prepare-sd-boot-card journal-plan CARD_PREFIX [WRITES]"
  , "       prepare-sd-boot-card journal-compare PREPARED_PREFIX PREFIX_SHA256 BUILD_ID READBACK_PREFIX"
  , "       prepare-sd-boot-card verify CARD_OR_PREFIX FFBOOT_SHA256 FFSYS_SHA256 [FOLDER/NAME=SHA256 ...]"
  , "       prepare-sd-boot-card write BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256 [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-write [--settings] BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256 SLOTS SLOTS_SHA256 PREFIX_SHA256 [FOLDER/NAME=JPEG ...]"
  , ""
  , "image writes the card's written prefix for a card of SECTORS 512-byte sectors to the new file OUTPUT."
  , "journal-image additionally reserves xm1trace.bin with exactly two allocation units from SLOTS in an image file."
  , "journal-layout independently reads the prefix and reports the two exclusive sector extents as JSON."
  , "--settings also reserves xm1set.bin, two allocation units with an empty settings slot each; settings-layout"
  , "reports where a prepared prefix keeps it as JSON."
  , "journal-seed creates the playback or startup experiment's two-slot seed."
  , "journal-recover selects the latest complete telemetry record from a regular card prefix file."
  , "journal-plan writes the startup journal's gate plan: the slots, their seed digests and the ordered write LBAs."
  , "journal-compare checks a startup readback against the reviewed prefix and permits changes only in its newer slot"
  , "and in the prefix's settings slots."
  , "verify reads a card image, prefix or read-back and requires exactly ffsys.bin and ffboot.bin with the digests,"
  , "and the listed DCIM files with theirs."
  , "write checks the device /dev/disk/by-id/... resolves to a removable whole /dev/sdX of exactly SECTORS sectors,"
  , "with 512-byte logical blocks and nothing mounted, writes the prefix and zeros its last 2048 sectors through"
  , "sudo dd, then reads the prefix back and verifies it. journal-write does the same for the journal-image prefix,"
  , "which must have PREFIX_SHA256, and also requires xm1trace.bin with SLOTS_SHA256 and the two exclusive slots."
  , "Only write and journal-write touch a device."
  , "Each FOLDER/NAME=JPEG puts the file JPEG on the card as DCIM/FOLDER/NAME, a DCF folder (NNNXXXXX) and file"
  , "(XXXXNNNN.JPG); folders and files keep the order given."
  ]

-- | Large enough for a 24 MiB ffboot.bin, the FATs of a 32 GiB card and a few camera JPEGs.
prefixLimit :: Int
prefixLimit = 128 * 1024 * 1024

data Inputs = Inputs { inputBoot :: B.ByteString, inputSystem :: B.ByteString, inputDcim :: [DcimFolder] }

-- | FOLDER/NAME=VALUE arguments, grouped by folder in the order folders first appear.
dcimArguments :: [String] -> IO [(String, [(String, String)])]
dcimArguments texts = do
  parsed <- mapM argument texts
  pure [(folder, [(name, value) | (folder', name, value) <- parsed, folder' == folder]) | folder <- nub [folder | (folder, _, _) <- parsed]]
  where
    argument text = case break (== '=') text of
      (target, '=' : value) | (folder, '/' : name) <- break (== '/') target, not (null value) -> pure (folder, name, value)
      _ -> H.failH ("not a FOLDER/NAME=VALUE DCIM argument: " ++ text)

readInputs :: FilePath -> FilePath -> [String] -> IO Inputs
readInputs boot system dcim = do
  folders <- dcimArguments dcim
  dcimFolders <- mapM (\(folder, files) -> do
      contents <- mapM (\(name, path) -> (,) name <$> H.readRegular (32 * 1024 * 1024) path) files
      either H.failH pure (dcimFolder folder contents)) folders
  Inputs <$> H.readRegular (32 * 1024 * 1024) boot <*> H.readRegular 4096 system <*> pure dcimFolders

sectorsArgument :: String -> IO Word64
sectorsArgument text = case reads text of
  [(value, "")] | value > 0 -> pure value
  _ -> H.failH ("not a sector count: " ++ text)

data Settings = WithSettings | WithoutSettings

settingsArgument :: [String] -> (Settings, [String])
settingsArgument ("--settings" : rest) = (WithSettings, rest)
settingsArgument rest = (WithoutSettings, rest)

prefix :: Settings -> Word64 -> [CardFile] -> Inputs -> IO B.ByteString
prefix settings sectors extra inputs = either H.failH pure $ do
  geometry <- cardGeometry sectors
  files <- sequence [cardFile "ffsys.bin" (inputSystem inputs), cardFile "ffboot.bin" (inputBoot inputs)]
  let render = case settings of
        WithSettings -> renderSettingsCard
        WithoutSettings -> renderCard
  render geometry (files ++ extra) (inputDcim inputs)

-- | The card holds exactly ffsys.bin, ffboot.bin and the DCIM files (FOLDER, [(NAME, SHA256)]) with the expected
-- digests.
verify :: B.ByteString -> String -> String -> [(String, String)] -> [(String, [(String, String)])] -> IO ()
verify bytes bootDigest systemDigest extra dcim = do
  entries <- either (H.failH . ("STOP " ++)) pure (readCard bytes)
  let folders = ["DCIM/" ++ folder | (folder, _) <- dcim]
      directories = if null dcim then [] else "DCIM" : folders
      expected = ("ffboot.bin", bootDigest) : ("ffsys.bin", systemDigest) : extra
        ++ [("DCIM/" ++ folder ++ "/" ++ name, digest) | (folder, files) <- dcim, (name, digest) <- files]
  unless (sort [entryName entry | entry <- entries, entryDirectory entry] == sort directories
          && sort [entryName entry | entry <- entries, not (entryDirectory entry)] == sort (map fst expected))
    (H.failH ("STOP card holds " ++ unwords (map entryName entries)))
  forM_ [entry | entry <- entries, not (entryDirectory entry)] $ \entry -> do
    digest <- H.sha256 (entryBytes entry)
    let wanted = fromMaybe "" (lookup (entryName entry) expected)
    unless (digest == wanted) (H.failH ("STOP " ++ entryName entry ++ " sha256 " ++ digest ++ " differs from " ++ wanted))
    putStrLn (entryName entry ++ " " ++ show (B.length (entryBytes entry)) ++ " bytes, sha256 " ++ digest)

image :: [String] -> IO ()
image (sectorsText : boot : system : output : dcim) = do
  sectors <- sectorsArgument sectorsText
  bytes <- prefix WithoutSettings sectors [] =<< readInputs boot system dcim
  writePrefix output bytes
  digest <- H.sha256 bytes
  putStrLn (output ++ ": card prefix of " ++ show (B.length bytes) ++ " bytes for " ++ show sectors ++ " sectors, sha256 " ++ digest)
image _ = H.failH usage

writePrefix :: FilePath -> B.ByteString -> IO ()
writePrefix output bytes = do
  exists <- doesPathExist output
  when exists (H.failH (output ++ " exists"))
  B.writeFile output bytes

journalImage :: Settings -> [String] -> IO ()
journalImage settings (sectorsText : boot : system : seed : output : dcim) = do
  sectors <- sectorsArgument sectorsText
  geometry <- either H.failH pure (cardGeometry sectors)
  let size = fromIntegral (geometryClusterSectors geometry) * 1024
  contents <- H.readRegular size seed
  unless (B.length contents == size) (H.failH "the journal seed must fill two allocation units")
  file <- either H.failH pure (cardFile "xm1trace.bin" contents)
  bytes <- prefix settings sectors [file] =<< readInputs boot system dcim
  slots <- either H.failH pure (readJournalSlots bytes)
  writePrefix output bytes
  reportSlots slots
journalImage _ _ = H.failH usage

settingsLayout :: FilePath -> IO ()
settingsLayout path = do
  place <- either H.failH pure . readSettingsPlace =<< H.readRegular prefixLimit path
  let (first, second) = placeSlots place
  BL.putStrLn (encode (object ["settings_file" .= object
    [ "directory_lba" .= placeDirectory place, "directory_entry" .= placeEntry place
    , "first_cluster" .= placeFirstCluster place, "bytes" .= placeBytes place, "fat_lba" .= placeFat place
    , "slot_a_lba" .= first, "slot_b_lba" .= second ]]))

journalLayout :: FilePath -> IO ()
journalLayout path = H.readRegular prefixLimit path >>= either H.failH reportSlots . readJournalSlots

-- | The prepared card's two slots and the generations' write order: generation @n@ to the slot
-- holding @n-2@, so B, A, B, A and so on from generation 2.
journalPlan :: [String] -> IO ()
journalPlan (path : rest) = do
  writes <- case rest of
    [] -> pure 6
    [text] -> case reads text of
      [(value, "")] | value >= 1 && value <= 6 -> pure value
      _ -> H.failH "not a write count between 1 and 6"
    _ -> H.failH usage
  bytes <- H.readRegular prefixLimit path
  layout <- either H.failH pure (bindStartupLayout bytes)
  let first = startupFirstLba layout
      next = first + 8
  bootDigest <- H.sha256 (startupBootSector layout)
  slotA <- H.sha256 (B.take 4096 (B.drop (fromIntegral first * 512) bytes))
  slotB <- H.sha256 (B.take 4096 (B.drop (fromIntegral next * 512) bytes))
  BL.putStrLn (encode (object ["startup_journal" .= object
    [ "first_lba" .= first, "card_sectors" .= startupCardSectors layout
    , "partition_boot_sha256" .= bootDigest
    , "slot_a_sha256" .= slotA, "slot_b_sha256" .= slotB
    , "writes" .= take writes (cycle [next, first])]]))
journalPlan _ = H.failH usage

sitesArgument :: [String] -> IO (Maybe FilePath, [String])
sitesArgument ("--sites" : path : rest) = pure (Just path, rest)
sitesArgument args = pure (Nothing, args)

journalRecover :: [String] -> IO ()
journalRecover args = do
  (sitesPath, rest) <- sitesArgument args
  case rest of
    [path] -> do
      bytes <- H.readRegular prefixLimit path
      sites <- maybe (pure M.empty) loadJournalSites sitesPath
      case startupJournal sites bytes of
        Right decoded -> BL.putStrLn (encode (startupRecoveryJson decoded))
        Left _ -> either H.failH reportJournal (recoverJournal bytes)
    _ -> H.failH usage

journalCompare :: [String] -> IO ()
journalCompare args = do
  (sitesPath, rest) <- sitesArgument args
  case rest of
    [preparedPath, expectedDigest, buildText, readbackPath] -> do
      build <- case reads buildText :: [(Integer, String)] of
        [(value, "")] | value > 0 && value <= fromIntegral (maxBound :: Word32) -> pure (BuildId (fromIntegral value))
        _ -> H.failH "not a startup build ID"
      prepared <- H.readRegular prefixLimit preparedPath
      digest <- H.sha256 prepared
      unless (digest == expectedDigest) (H.failH "STOP prepared prefix SHA-256 differs from the reviewed one")
      layout <- either H.failH pure (bindStartupLayout prepared)
      readback <- H.readRegular prefixLimit readbackPath
      let slotStart = fromIntegral (startupFirstLba layout) * 512
          journalSpan = (slotStart, 16 * 512)
          settingsSpans = case readSettingsPlace prepared of
            Right place -> [(fromIntegral lba * 512, slotBytes) | lba <- [fst (placeSlots place), snd (placeSlots place)]]
            Left _ -> []
          outside bytes = go 0 (sort (journalSpan : settingsSpans))
            where
              go at [] = [B.drop at bytes]
              go at ((start, size) : rest') = B.take (start - at) (B.drop at bytes) : go (start + size) rest'
      unless (B.length readback == B.length prepared) (H.failH "STOP readback length differs from the prepared prefix")
      unless (outside readback == outside prepared) (H.failH "STOP readback changed bytes outside the journal and settings slots")
      sites <- maybe (pure M.empty) loadJournalSites sitesPath
      case startupJournal sites readback of
        Right decoded
          | recoveryStatus decoded == "inconsistent" ->
              H.failH ("STOP journal slots are inconsistent: " ++ recoveryReason decoded)
          | otherwise -> do
              case recoverySample decoded of
                Just generation ->
                  unless (BuildId (generationBuild generation) == build) (H.failH "STOP receipt is from a different firmware build")
                Nothing -> pure ()
              BL.putStrLn (encode (startupRecoveryJson decoded))
        Left _ -> do
          decoded <- either H.failH pure (recoverJournal readback)
          case decoded of
            StartupComplete sample ->
              unless (BuildId (startupBuild sample) == build) (H.failH "STOP receipt is from a different firmware build")
            _ -> pure ()
          reportJournal decoded
    _ -> H.failH usage

reportJournal :: JournalRecovery -> IO ()
reportJournal decoded =
  BL.putStrLn (encode (case decoded of
    SeedOnly -> object ["generation" .= (1 :: Int), "status" .= ("seed" :: String)]
    PriorOnly -> object ["generation" .= (1 :: Int), "status" .= ("newer-invalid" :: String)]
    PlaybackComplete sample -> object
      [ "generation" .= (2 :: Int), "status" .= ("complete" :: String), "build" .= sampleBuild sample
      , "tick" .= sampleTick sample, "preview_bytes" .= previewBytes sample, "image_bytes" .= imageBytes sample
      , "slot_a_read_status" .= firstReadStatus sample, "slot_b_read_status" .= secondReadStatus sample
      , "capacity_sectors" .= mediaCapacity sample
      ]
    StartupComplete sample -> object
      [ "generation" .= (2 :: Int), "status" .= ("complete" :: String), "build" .= startupBuild sample
      , "tick" .= startupTick sample, "capacity_sectors" .= startupCapacity sample
      , "root_receipt_words" .= rootWords sample, "application_receipt_words" .= applicationWords sample
      ]))

reportSlots :: (JournalSlot, JournalSlot) -> IO ()
reportSlots (first, second) = do
  let spanValue slot = object ["first_lba" .= slotFirstSector slot, "sectors" .= slotSectorCount slot]
  BL.putStrLn (encode (object ["slot_a" .= spanValue first, "slot_b" .= spanValue second]))

readFact :: FilePath -> IO String
readFact path = filter (/= '\n') <$> readFile path

deviceFacts :: FilePath -> IO DeviceFacts
deviceFacts byId = do
  unless ("/dev/disk/by-id/" `isPrefixOf` byId) (H.failH "STOP the device must be named by its /dev/disk/by-id/ path")
  resolved <- canonicalizePath byId
  let block = "/sys/block" </> takeFileName resolved
  removable <- readFact (block </> "removable")
  sectors <- readFact (block </> "size")
  logical <- readFact (block </> "queue/logical_block_size")
  mounts <- lines <$> readProcess "findmnt" ["-rno", "SOURCE"] ""
  pure DeviceFacts
    { deviceResolved = resolved
    , deviceRemovable = removable == "1"
    , deviceSectors = read sectors
    , deviceLogicalBlock = read logical
    , deviceMounted = any (resolved `isPrefixOf`) mounts
    }

-- | The digests of the input DCIM files, as 'verify' takes them.
dcimDigests :: Inputs -> IO [(String, [(String, String)])]
dcimDigests inputs = mapM (\folder -> (,) (dcimFolderName folder) <$> mapM (\(name, bytes) -> (,) name <$> H.sha256 bytes) (dcimFolderFiles folder))
  (inputDcim inputs)

-- | The prepared journal slots and the digests a journal card is written against.
data JournalInput = JournalInput { journalSeed :: FilePath, journalSeedDigest :: String, journalPrefixDigest :: String }

write :: Settings -> Maybe JournalInput -> [String] -> IO ()
write settings journal (byId : sectorsText : boot : bootDigest : system : systemDigest : dcim) = do
  sectors <- sectorsArgument sectorsText
  inputs <- readInputs boot system dcim
  bootActual <- H.sha256 (inputBoot inputs)
  systemActual <- H.sha256 (inputSystem inputs)
  unless (bootActual == bootDigest && systemActual == systemDigest) (H.failH "STOP input digests differ from the given ones")
  dcimExpected <- dcimDigests inputs
  journalFile <- case journal of
    Nothing -> pure []
    Just slots -> do
      geometry <- either H.failH pure (cardGeometry sectors)
      let size = fromIntegral (geometryClusterSectors geometry) * 1024
      contents <- H.readRegular size (journalSeed slots)
      seedActual <- H.sha256 contents
      unless (B.length contents == size && seedActual == journalSeedDigest slots) (H.failH "STOP the journal seed differs from the given one")
      file <- either H.failH pure (cardFile "xm1trace.bin" contents)
      pure [(file, ("xm1trace.bin", seedActual))]
  bytes <- prefix settings sectors (map fst journalFile) inputs
  settingsFile <- case settings of
    WithoutSettings -> pure []
    WithSettings -> do
      file <- either H.failH pure (readSettingsPlace bytes >> readExclusiveFile settingsFileName bytes)
      digest <- H.sha256 (exclusiveContents file)
      pure [(settingsFileName, digest)]
  let extra = map snd journalFile ++ settingsFile
  case journal of
    Nothing -> pure ()
    Just slots -> do
      prefixActual <- H.sha256 bytes
      unless (prefixActual == journalPrefixDigest slots) (H.failH "STOP the journal prefix differs from the reviewed one")
      _ <- either H.failH pure (readJournalSlots bytes)
      pure ()
  facts <- deviceFacts byId
  either H.failH pure (checkDevice sectors facts)
  let device = deviceResolved facts
  putStrLn ("target " ++ device ++ " (" ++ show (sectors * 512) ++ " bytes), prefix " ++ show (B.length bytes) ++ " bytes")
  H.withTemporary "sd-boot-card" $ \directory -> do
    let written = directory </> "prefix.bin"
        readback = directory </> "readback.bin"
    B.writeFile written bytes
    callProcess "sudo" ["dd", "if=" ++ written, "of=" ++ device, "bs=4M", "conv=notrunc,fsync", "status=none"]
    callProcess "sudo" ["dd", "if=/dev/zero", "of=" ++ device, "bs=512", "seek=" ++ show (sectors - 2048), "count=2048", "conv=notrunc,fsync", "status=none"]
    callProcess "sudo" ["blockdev", "--flushbufs", device]
    callProcess "sudo" ["dd", "if=" ++ device, "of=" ++ readback, "bs=4M", "iflag=count_bytes", "count=" ++ show (B.length bytes), "status=none"]
    back <- H.readRegular prefixLimit readback
    unless (back == bytes) (H.failH "STOP the read-back prefix differs from the written one")
    verify back bootDigest systemDigest extra dcimExpected
  putStrLn ("PASS card ready: ffsys.bin, ffboot.bin" ++ concatMap ((", " ++) . fst) extra ++ " and the listed DCIM files only, digests match")
write _ _ _ = H.failH usage

run :: [String] -> IO ()
run ("image" : rest) = image rest
run ("journal-image" : rest) = uncurry journalImage (settingsArgument rest)
run ["journal-layout", path] = journalLayout path
run ["settings-layout", path] = settingsLayout path
run ("journal-plan" : rest) = journalPlan rest
run ["journal-seed", output] = writePrefix output playbackSeed
run ["journal-seed", "startup", output] = writePrefix output startupSeed
run ("journal-recover" : rest) = journalRecover rest
run ("journal-compare" : rest) = journalCompare rest
run ("verify" : card : bootDigest : systemDigest : dcim) = do
  bytes <- withBinaryFile card ReadMode (`B.hGet` prefixLimit)
  verify bytes bootDigest systemDigest [] =<< dcimArguments dcim
  putStrLn "PASS card holds ffsys.bin, ffboot.bin and the listed DCIM files only, digests match"
run ("write" : rest) = write WithoutSettings Nothing rest
run ("journal-write" : rest)
  | (settings, byId : sectors : boot : bootDigest : system : systemDigest : seed : seedDigest : prefixDigest : dcim) <- settingsArgument rest =
      write settings (Just (JournalInput seed seedDigest prefixDigest)) (byId : sectors : boot : bootDigest : system : systemDigest : dcim)
run _ = H.failH usage

main :: IO ()
main = do
  result <- try (getArgs >>= run) :: IO (Either SomeException ())
  case result of
    Left failure -> hPutStrLn stderr (displayException failure) >> exitFailure
    Right () -> pure ()
