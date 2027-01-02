{-# LANGUAGE OverloadedStrings #-}
-- | Builds, checks and writes the SD-boot card of `SdBootCard` for one `//recovery:build-sd-ram-image` output.
module Main (main) where

import CardArea
import Control.Exception (IOException, SomeException, displayException, try)
import Control.Monad (forM_, unless, when)
import Data.Aeson (Value (Object), encode, object, toJSON, (.=))
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as BL
import Data.List (isPrefixOf, nub, sort)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isJust)
import Data.Word (Word16, Word32, Word64)
import qualified FujiAF.Host as H
import PlaybackJournal (JournalRecovery (..), PlaybackSample (..), StartupLayout (..), StartupSample (..), bindStartupLayout, playbackSeed, recoverJournal, startupSeed)
import Replacement.FixedImage.Record (BuildId (..))
import StartupJournal (AreaCopy (..), StartupGeneration (..), StartupRecovery (..), areaCopies, copyCheck, loadJournalSites, recordedCopies, startupAreaJournal, startupJournal, startupRecoveryJson)
import qualified StartupJournal as Startup
import SdBootCard
import System.Directory (canonicalizePath, doesPathExist)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath (takeFileName, (</>))
import System.IO (IOMode (ReadMode), hPutStrLn, stderr, withBinaryFile)
import System.Process (callProcess, readProcess)

usage :: String
usage = unlines
  [ "usage: prepare-sd-boot-card image SECTORS FFBOOT FFSYS OUTPUT [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-image [--area] SECTORS FFBOOT FFSYS SLOTS OUTPUT [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-layout CARD_PREFIX"
  , "       prepare-sd-boot-card settings-area CARD_PREFIX"
  , "       prepare-sd-boot-card settings-repair BY_ID_DEVICE SECTORS"
  , "       prepare-sd-boot-card journal-seed [startup] OUTPUT"
  , "       prepare-sd-boot-card journal-recover CARD_PREFIX"
  , "       prepare-sd-boot-card journal-inspect-slots [--sites SITES] SLOT_A SLOT_B"
  , "       prepare-sd-boot-card journal-plan CARD_PREFIX [WRITES]"
  , "       prepare-sd-boot-card journal-compare PREPARED_PREFIX PREFIX_SHA256 BUILD_ID READBACK_PREFIX"
  , "       prepare-sd-boot-card verify CARD_OR_PREFIX FFBOOT_SHA256 FFSYS_SHA256 [FOLDER/NAME=SHA256 ...]"
  , "       prepare-sd-boot-card write [--replace-contents] [--reset-journal] [--reset-settings] BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256 [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card journal-write [--area] [--replace-contents] [--reset-journal] [--reset-settings] BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256 SLOTS SLOTS_SHA256 PREFIX_SHA256 [FOLDER/NAME=JPEG ...]"
  , ""
  , "image writes the card's written prefix for a card of SECTORS 512-byte sectors to the new file OUTPUT."
  , "journal-image additionally reserves xm1trace.bin with exactly two allocation units from SLOTS in an image file."
  , "journal-layout independently reads the prefix and reports the two exclusive sector extents as JSON."
  , "--area lays out the card area before the partition: a marker with a card number drawn at random, two empty settings"
  , "slots and two empty journal slots. xm1trace.bin stays for images whose journal is there. journal-write does it after"
  , "checking PREFIX_SHA256, which is that of a prefix without the area, so every card gets its own number. settings-area"
  , "reports the number and the slots of a prefix. settings-repair puts a"
  , "copy of the whole slot in the place of one that is not."
  , "journal-seed creates the playback or startup experiment's two-slot seed."
  , "journal-recover selects the latest complete telemetry record from a regular card prefix file."
  , "journal-inspect-slots decodes two regular 4096-byte slot files without checking the card or its layout."
  , "journal-plan writes the startup journal's gate plan: the slots, their seed digests and the ordered write LBAs."
  , "journal-compare checks a startup readback against the reviewed prefix and permits changes only in its newer slot"
  , "and in the area's slots, which must be ours and one settings slot whole. It compares each slot's copy in the area."
  , "verify reads a card image, prefix or read-back and requires exactly ffsys.bin and ffboot.bin with the digests,"
  , "and the listed DCIM files with theirs."
  , "write checks the device /dev/disk/by-id/... resolves to a removable whole /dev/sdX of exactly SECTORS sectors,"
  , "with 512-byte logical blocks and nothing mounted, writes the prefix and zeros its last 2048 sectors through"
  , "sudo dd, then reads the prefix back and verifies it. journal-write does the same for the journal-image prefix,"
  , "which must have PREFIX_SHA256, and also requires xm1trace.bin with SLOTS_SHA256 and the two exclusive slots."
  , "Both refuse a card that holds other files than these, unless --replace-contents, a journal that was written,"
  , "unless --reset-journal, and settings slots that were, unless --reset-settings. A card whose files they cannot read"
  , "needs the first two. With all three the card is not read first."
  , "Only write, journal-write and settings-repair touch a device."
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

-- | The options before the arguments of a command.
data Options = Options { withCardArea :: Bool, replaceContents :: Bool, resetJournal :: Bool, resetSettings :: Bool }

optionsArgument :: [String] -> (Options, [String])
optionsArgument = go (Options False False False False)
  where
    go options arguments = case arguments of
      "--area" : rest -> go options {withCardArea = True} rest
      "--replace-contents" : rest -> go options {replaceContents = True} rest
      "--reset-journal" : rest -> go options {resetJournal = True} rest
      "--reset-settings" : rest -> go options {resetSettings = True} rest
      _ -> (options, arguments)

-- | The prefix with a card area of its own number, if asked for.
addArea :: Options -> B.ByteString -> IO B.ByteString
addArea options bytes
  | withCardArea options = do
      number <- withBinaryFile "/dev/urandom" ReadMode (`B.hGet` 8)
      either H.failH pure ((`withArea` bytes) =<< cardNumber number)
  | otherwise = pure bytes

prefix :: Word64 -> [CardFile] -> Inputs -> IO B.ByteString
prefix sectors extra inputs = either H.failH pure $ do
  geometry <- cardGeometry sectors
  files <- sequence [cardFile "ffsys.bin" (inputSystem inputs), cardFile "ffboot.bin" (inputBoot inputs)]
  renderCard geometry (files ++ extra) (inputDcim inputs)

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
  bytes <- prefix sectors [] =<< readInputs boot system dcim
  writePrefix output bytes
  digest <- H.sha256 bytes
  putStrLn (output ++ ": card prefix of " ++ show (B.length bytes) ++ " bytes for " ++ show sectors ++ " sectors, sha256 " ++ digest)
image _ = H.failH usage

writePrefix :: FilePath -> B.ByteString -> IO ()
writePrefix output bytes = do
  exists <- doesPathExist output
  when exists (H.failH (output ++ " exists"))
  B.writeFile output bytes

journalImage :: Options -> [String] -> IO ()
journalImage options (sectorsText : boot : system : seed : output : dcim) = do
  sectors <- sectorsArgument sectorsText
  geometry <- either H.failH pure (cardGeometry sectors)
  let size = fromIntegral (geometryClusterSectors geometry) * 1024
  contents <- H.readRegular size seed
  unless (B.length contents == size) (H.failH "the journal seed must fill two allocation units")
  file <- either H.failH pure (cardFile "xm1trace.bin" contents)
  bytes <- addArea options =<< prefix sectors [file] =<< readInputs boot system dcim
  slots <- either H.failH pure (readJournalSlots bytes)
  writePrefix output bytes
  reportSlots slots
journalImage _ _ = H.failH usage

settingsArea :: FilePath -> IO ()
settingsArea path = do
  card <- H.readRegular prefixLimit path
  number <- maybe (H.failH "the card has no settings area") pure (readArea card)
  BL.putStrLn (encode (object ["card_number" .= cardNumberText number, "settings_slots" .= slotsJson (settingsSlots number card)]))

slotsJson :: Slots -> Value
slotsJson slots = toJSON (map slotJson [slotA slots, slotB slots])

slotJson :: SlotState -> Value
slotJson state = case state of
  Whole generation _ -> object ["status" .= ("whole" :: String), "generation" .= generation]
  Torn -> object ["status" .= ("torn" :: String)]
  Foreign -> object ["status" .= ("foreign" :: String)]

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
        Right decoded -> BL.putStrLn (encode (uncurry withSource (newerRecovery sites bytes decoded)))
        Left _ -> either H.failH reportJournal (recoverJournal bytes)
    _ -> H.failH usage

journalInspectSlots :: [String] -> IO ()
journalInspectSlots args = do
  (sitesPath, rest) <- sitesArgument args
  case rest of
    [pathA, pathB] -> do
      first <- H.readRegular Startup.slotBytes pathA
      second <- H.readRegular Startup.slotBytes pathB
      unless (B.length first == Startup.slotBytes && B.length second == Startup.slotBytes)
        (H.failH "journal inspection requires two complete slot files")
      sites <- maybe (pure M.empty) loadJournalSites sitesPath
      BL.putStrLn (encode (object
        [ "scope" .= ("raw-slot-evidence" :: String)
        , "journal" .= startupRecoveryJson (Startup.startupSlots sites first second)
        ]))
    _ -> H.failH usage

-- | The file's journal, or the area's if that one reached a later generation.
newerRecovery :: M.Map Word16 String -> B.ByteString -> StartupRecovery -> (String, StartupRecovery)
newerRecovery sites card file = case (\number -> startupAreaJournal sites (journalRecords number card)) <$> readArea card of
  Just area | recoveryGeneration area > recoveryGeneration file -> ("area", area)
  _ -> ("file", file)

withSource :: String -> StartupRecovery -> Value
withSource source recovery = case startupRecoveryJson recovery of
  Object fields -> Object (KM.insert "source" (toJSON source) fields)
  other -> other

slotCopies :: B.ByteString -> CardNumber -> StartupLayout -> [AreaCopy]
slotCopies card number layout = areaCopies (slotOf first, slotOf (first + 8)) (journalRecords number card)
  where
    first = startupFirstLba layout
    slotOf lba = B.take 4096 (B.drop (fromIntegral lba * 512) card)

-- | Each slot's copy in the area against the file's.
copiesJson :: B.ByteString -> CardNumber -> StartupLayout -> Value
copiesJson card number layout = toJSON (map name (slotCopies card number layout))
  where
    name copy = case copy of { CopyEqual -> "equal"; CopyMissing -> "missing"; CopyDiffers -> "differs"; CopyForeign -> "not ours" } :: String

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
          slotEnd = slotStart + 16 * 512
          area = readArea readback
          compared = if isJust area then outsideArea else id
          (before, after) = (compared prepared, compared readback)
      unless (B.length readback == B.length prepared) (H.failH "STOP readback length differs from the prepared prefix")
      unless (B.take slotStart after == B.take slotStart before
        && B.drop slotEnd after == B.drop slotEnd before) (H.failH "STOP readback changed bytes outside the journal and settings slots")
      settings <- case area of
        Nothing -> pure []
        Just number -> do
          unless (maybe True (== number) (readArea prepared)) (H.failH "STOP the settings area is another card's")
          let slots = settingsSlots number readback
              states = [slotA slots, slotB slots]
          when (Foreign `elem` states) (H.failH "STOP a settings slot holds a sector that is not ours")
          when (all (== Torn) states) (H.failH "STOP no settings slot is whole")
          pure ["settings_slots" .= slotsJson slots, "settings_changed" .= not (unused number slots)
            , "area_copies" .= copiesJson readback number layout]
      let report value = BL.putStrLn (encode (case value of
            Object fields -> Object (KM.fromList settings <> fields)
            other -> other))
      sites <- maybe (pure M.empty) loadJournalSites sitesPath
      case (\file -> (file, newerRecovery sites readback file)) <$> startupJournal sites readback of
        Right (file, (source, decoded))
          | recoveryStatus decoded == "inconsistent" ->
              H.failH ("STOP journal slots are inconsistent: " ++ recoveryReason decoded)
          | otherwise -> do
              case recoverySample decoded of
                Just generation ->
                  unless (BuildId (generationBuild generation) == build) (H.failH "STOP receipt is from a different firmware build")
                Nothing -> pure ()
              let checked = [ "copy_check" .= copyCheck record (recoveryGeneration decoded) file (startupAreaJournal sites (journalRecords number readback)) (slotCopies readback number layout)
                            | Just number <- [area], Just record <- [recordedCopies =<< recoverySample decoded] ]
              report (case withSource source decoded of { Object fields -> Object (KM.fromList checked <> fields); other -> other })
        Left _ -> do
          decoded <- either H.failH pure (recoverJournal readback)
          case decoded of
            StartupComplete sample ->
              unless (BuildId (startupBuild sample) == build) (H.failH "STOP receipt is from a different firmware build")
            _ -> pure ()
          report (journalJson decoded)
    _ -> H.failH usage

reportJournal :: JournalRecovery -> IO ()
reportJournal = BL.putStrLn . encode . journalJson

journalJson :: JournalRecovery -> Value
journalJson decoded = case decoded of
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
      ]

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

-- | Stops before a card whose files, journal or settings the write would destroy.
guardCard :: Options -> Inputs -> B.ByteString -> IO ()
guardCard options inputs card = do
  case readCard card of
    Left reason -> unless (replaceContents options && resetJournal options || B.all (== 0) (B.take (1024 * 1024) card)) $
      H.failH ("STOP cannot tell what the card holds: " ++ reason ++ "; --replace-contents with --reset-journal writes it anyway")
    Right entries -> do
      let ours = ["ffsys.bin", "ffboot.bin", "xm1trace.bin"]
          photos = [("DCIM/" ++ dcimFolderName folder ++ "/" ++ name, bytes) | folder <- inputDcim inputs, (name, bytes) <- dcimFolderFiles folder]
          others = [entryName entry | entry <- entries, not (entryDirectory entry), entryName entry `notElem` ours
            , lookup (entryName entry) photos /= Just (entryBytes entry)]
          written = or [entryBytes entry `notElem` [playbackSeed, startupSeed] | entry <- entries, entryName entry == "xm1trace.bin"]
      unless (replaceContents options || null others)
        (H.failH ("STOP the card holds other files: " ++ unwords (take 10 others) ++ "; --replace-contents destroys them"))
      when written stopWritten
  let (settingsLook, journalLooks) = looksUsed card
      inArea holds = maybe False (\number -> not (holds number)) (readArea card)
  when (journalLooks || inArea (`journalUnused` card)) stopWritten
  when ((settingsLook || inArea (\number -> unused number (settingsSlots number card))) && not (resetSettings options))
    (H.failH "STOP the card's settings slots were used; --reset-settings empties them")
  where
    stopWritten = unless (resetJournal options) (H.failH "STOP the card's journal was written; --reset-journal empties it")

-- | COUNT sectors of the device from FIRST, fewer at its end, or nothing if they cannot be read.
readSectors :: FilePath -> FilePath -> Word32 -> Int -> IO (Maybe B.ByteString)
readSectors directory device first count = do
  let path = directory </> "device.bin"
  result <- try (callProcess "sudo" ["dd", "if=" ++ device, "of=" ++ path, "bs=512", "skip=" ++ show first, "count=" ++ show count, "status=none"])
  case result of
    Left problem -> do
      hPutStrLn stderr (displayException (problem :: IOException))
      pure Nothing
    Right () -> Just <$> H.readRegular prefixLimit path

readDevice :: FilePath -> FilePath -> Int -> IO B.ByteString
readDevice directory device bytes =
  readSectors directory device 0 (bytes `div` 512) >>= maybe (H.failH "STOP the card cannot be read") pure

settingsRepair :: String -> String -> IO ()
settingsRepair byId sectorsText = do
  sectors <- sectorsArgument sectorsText
  facts <- deviceFacts byId
  either H.failH pure (checkDevice sectors facts)
  let device = deviceResolved facts
  H.withTemporary "settings-repair" $ \directory -> do
    let sector at = maybe (H.failH ("STOP sector " ++ show at ++ " cannot be read")) pure =<< readSectors directory device at 1
        area = do
          table <- sector 0
          marker <- sector (unitFirst Marker)
          let card = B.concat [table, B.replicate (fromIntegral (unitFirst Marker - 1) * 512) 0, marker]
          maybe (H.failH "STOP the card has no settings area in front of its partitions") pure (readArea card)
        -- An unreadable slot is what a cut can leave; writing it makes it readable again.
        slot number unit = maybe Foreign (slotState number unit) <$> readSectors directory device (unitFirst unit) (slotBytes `div` 512)
        slots number = Slots <$> slot number SettingsA <*> slot number SettingsB
    number <- area
    before <- slots number
    (unit, bytes) <- either (H.failH . ("STOP " ++)) pure (repair number before)
    let written = directory </> "slot.bin"
    B.writeFile written bytes
    callProcess "sudo" ["dd", "if=" ++ written, "of=" ++ device, "bs=512", "seek=" ++ show (unitFirst unit), "conv=notrunc,fsync", "status=none"]
    callProcess "sudo" ["blockdev", "--flushbufs", device]
    after <- (\again found -> if again == number then found else Slots Foreign Foreign) <$> area <*> slots number
    case after of
      Slots a@Whole {} b | a == b -> putStrLn ("PASS " ++ show unit ++ " is a copy of the other slot")
      _ -> H.failH "STOP the read-back slots are not whole and equal"

write :: Options -> Maybe JournalInput -> [String] -> IO ()
write options journal (byId : sectorsText : boot : bootDigest : system : systemDigest : dcim) = do
  sectors <- sectorsArgument sectorsText
  inputs <- readInputs boot system dcim
  bootActual <- H.sha256 (inputBoot inputs)
  systemActual <- H.sha256 (inputSystem inputs)
  unless (bootActual == bootDigest && systemActual == systemDigest) (H.failH "STOP input digests differ from the given ones")
  dcimExpected <- dcimDigests inputs
  extra <- case journal of
    Nothing -> pure []
    Just slots -> do
      geometry <- either H.failH pure (cardGeometry sectors)
      let size = fromIntegral (geometryClusterSectors geometry) * 1024
      contents <- H.readRegular size (journalSeed slots)
      seedActual <- H.sha256 contents
      unless (B.length contents == size && seedActual == journalSeedDigest slots) (H.failH "STOP the journal seed differs from the given one")
      file <- either H.failH pure (cardFile "xm1trace.bin" contents)
      pure [(file, ("xm1trace.bin", seedActual))]
  reviewed <- prefix sectors (map fst extra) inputs
  case journal of
    Nothing -> pure ()
    Just slots -> do
      prefixActual <- H.sha256 reviewed
      unless (prefixActual == journalPrefixDigest slots) (H.failH "STOP the journal prefix differs from the reviewed one")
      _ <- either H.failH pure (readJournalSlots reviewed)
      pure ()
  bytes <- addArea options reviewed
  facts <- deviceFacts byId
  either H.failH pure (checkDevice sectors facts)
  let device = deviceResolved facts
  putStrLn ("target " ++ device ++ " (" ++ show (sectors * 512) ++ " bytes), prefix " ++ show (B.length bytes) ++ " bytes")
  H.withTemporary "sd-boot-card" $ \directory -> do
    let written = directory </> "prefix.bin"
    unless (replaceContents options && resetJournal options && resetSettings options) (guardCard options inputs =<< readDevice directory device prefixLimit)
    B.writeFile written bytes
    callProcess "sudo" ["dd", "if=" ++ written, "of=" ++ device, "bs=4M", "conv=notrunc,fsync", "status=none"]
    callProcess "sudo" ["dd", "if=/dev/zero", "of=" ++ device, "bs=512", "seek=" ++ show (sectors - 2048), "count=2048", "conv=notrunc,fsync", "status=none"]
    callProcess "sudo" ["blockdev", "--flushbufs", device]
    back <- readDevice directory device (B.length bytes)
    unless (back == bytes) (H.failH "STOP the read-back prefix differs from the written one")
    verify back bootDigest systemDigest (map snd extra) dcimExpected
  putStrLn ("PASS card ready: ffsys.bin, ffboot.bin" ++ concatMap ((", " ++) . fst . snd) extra ++ " and the listed DCIM files only, digests match")
write _ _ _ = H.failH usage

run :: [String] -> IO ()
run ("image" : rest) = image rest
run ("journal-image" : rest) = uncurry journalImage (optionsArgument rest)
run ["settings-area", path] = settingsArea path
run ["settings-repair", byId, sectors] = settingsRepair byId sectors
run ["journal-layout", path] = journalLayout path
run ("journal-plan" : rest) = journalPlan rest
run ["journal-seed", output] = writePrefix output playbackSeed
run ["journal-seed", "startup", output] = writePrefix output startupSeed
run ("journal-recover" : rest) = journalRecover rest
run ("journal-inspect-slots" : rest) = journalInspectSlots rest
run ("journal-compare" : rest) = journalCompare rest
run ("verify" : card : bootDigest : systemDigest : dcim) = do
  bytes <- withBinaryFile card ReadMode (`B.hGet` prefixLimit)
  verify bytes bootDigest systemDigest [] =<< dcimArguments dcim
  putStrLn "PASS card holds ffsys.bin, ffboot.bin and the listed DCIM files only, digests match"
run ("write" : rest) | (options, arguments) <- optionsArgument rest, not (withCardArea options) = write options Nothing arguments
run ("journal-write" : rest)
  | (options, byId : sectors : boot : bootDigest : system : systemDigest : seed : seedDigest : prefixDigest : dcim) <- optionsArgument rest =
      write options (Just (JournalInput seed seedDigest prefixDigest)) (byId : sectors : boot : bootDigest : system : systemDigest : dcim)
run _ = H.failH usage

main :: IO ()
main = do
  result <- try (getArgs >>= run) :: IO (Either SomeException ())
  case result of
    Left failure -> hPutStrLn stderr (displayException failure) >> exitFailure
    Right () -> pure ()
