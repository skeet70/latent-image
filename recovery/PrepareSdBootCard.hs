{-# LANGUAGE CPP #-}
-- | Builds, checks and writes the SD-boot card of `SdBootCard` for one `//recovery:build-sd-ram-image` output.
module Main (main) where

import Control.Exception (SomeException, displayException, try)
import Control.Monad (forM_, unless, when)
import qualified Data.ByteString as B
import Data.List (isPrefixOf, nub, sort)
import Data.Maybe (fromMaybe)
import Data.Word (Word64)
import qualified ExactSdMedium as Exact
#ifdef linux_HOST_OS
import Data.Aeson (ToJSON)
import qualified ExactSdDeviceLinux as Device
import ExactSdSupervisor (DeadlineMicros(..), supervise)
#endif
import qualified FujiAF.Host as H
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
  , "       prepare-sd-boot-card verify CARD_OR_PREFIX FFBOOT_SHA256 FFSYS_SHA256 [FOLDER/NAME=SHA256 ...]"
  , "       prepare-sd-boot-card write BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256 [FOLDER/NAME=JPEG ...]"
  , "       prepare-sd-boot-card check-exact-source FFBOOT FFSYS CONFIRMED_SHA256"
  , "       prepare-sd-boot-card verify-exact-file REGULAR_IMAGE"
#ifdef linux_HOST_OS
  , "       prepare-sd-boot-card inspect-exact-target BY_ID_DEVICE --owner-identified-card MARK"
  , "       prepare-sd-boot-card write-exact BY_ID_DEVICE --confirmed-disposable-card MARK TARGET_RECEIPT ACCEPTED_TARGET_SHA256 FFBOOT FFSYS CONFIRMED_SHA256"
  , "       prepare-sd-boot-card verify-exact-reinserted BY_ID_DEVICE --owner-reinserted-card MARK FIRST_RECEIPT ACCEPTED_SHA256"
#endif
  , ""
  , "image writes the card's written prefix for a card of SECTORS 512-byte sectors to the new file OUTPUT."
  , "verify reads a card image, prefix or read-back and requires exactly ffsys.bin and ffboot.bin with the digests,"
  , "and the listed DCIM files with theirs."
  , "write checks the device /dev/disk/by-id/... resolves to a removable whole /dev/sdX of exactly SECTORS sectors,"
  , "with 512-byte logical blocks and nothing mounted, writes the prefix and zeros its last 2048 sectors through"
  , "sudo dd, then reads the prefix back and verifies it."
  , "Exact mode is only for the frozen Body B no-charge boot image. It validates every logical byte, including zeros."
#ifdef linux_HOST_OS
  , "write-exact erases the separately approved expendable card and emits its first read-only verification receipt."
  , "It requires the exact hash of the previously accepted read-only target inspection receipt."
  , "verify-exact-reinserted is read-only. It requires the same owner-identified card, reader and accepted receipt."
#endif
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

prefix :: Word64 -> Inputs -> IO B.ByteString
prefix sectors inputs = either H.failH pure $ do
  geometry <- cardGeometry sectors
  files <- sequence [cardFile "ffsys.bin" (inputSystem inputs), cardFile "ffboot.bin" (inputBoot inputs)]
  renderCard geometry files (inputDcim inputs)

-- | The card holds exactly ffsys.bin, ffboot.bin and the DCIM files (FOLDER, [(NAME, SHA256)]) with the expected
-- digests.
verify :: B.ByteString -> String -> String -> [(String, [(String, String)])] -> IO ()
verify bytes bootDigest systemDigest dcim = do
  entries <- either (H.failH . ("STOP " ++)) pure (readCard bytes)
  let folders = ["DCIM/" ++ folder | (folder, _) <- dcim]
      directories = if null dcim then [] else "DCIM" : folders
      expected = ("ffboot.bin", bootDigest) : ("ffsys.bin", systemDigest)
        : [("DCIM/" ++ folder ++ "/" ++ name, digest) | (folder, files) <- dcim, (name, digest) <- files]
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
  exists <- doesPathExist output
  when exists (H.failH (output ++ " exists"))
  bytes <- prefix sectors =<< readInputs boot system dcim
  B.writeFile output bytes
  digest <- H.sha256 bytes
  putStrLn (output ++ ": card prefix of " ++ show (B.length bytes) ++ " bytes for " ++ show sectors ++ " sectors, sha256 " ++ digest)
image _ = H.failH usage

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

write :: [String] -> IO ()
write (byId : sectorsText : boot : bootDigest : system : systemDigest : dcim) = do
  sectors <- sectorsArgument sectorsText
  inputs <- readInputs boot system dcim
  bootActual <- H.sha256 (inputBoot inputs)
  systemActual <- H.sha256 (inputSystem inputs)
  unless (bootActual == bootDigest && systemActual == systemDigest) (H.failH "STOP input digests differ from the given ones")
  dcimExpected <- dcimDigests inputs
  bytes <- prefix sectors inputs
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
    verify back bootDigest systemDigest dcimExpected
  putStrLn "PASS card ready: ffsys.bin, ffboot.bin and the listed DCIM files only, digests match"
write _ = H.failH usage

run :: [String] -> IO ()
run ("image" : rest) = image rest
run ("verify" : card : bootDigest : systemDigest : dcim) = do
  bytes <- withBinaryFile card ReadMode (`B.hGet` prefixLimit)
  verify bytes bootDigest systemDigest =<< dcimArguments dcim
  putStrLn "PASS card holds ffsys.bin, ffboot.bin and the listed DCIM files only, digests match"
run ("write" : rest) = write rest
run ["check-exact-source", boot, system, confirmed] = do
  digest <- either H.failH pure (Exact.parseDigest confirmed)
  Exact.printReceipt . Exact.sourceReadback =<< Exact.role2Source digest boot system
run ["verify-exact-file", file] = Exact.printReceipt =<< Exact.verifyFile Exact.role2Spec file
#ifdef linux_HOST_OS
run ["inspect-exact-target", byId, "--owner-identified-card", mark] = do
  (reader, custody) <- exactCustody byId mark
  runMediaPhase 20 (Exact.inspectTarget Exact.role2Spec custody (Device.reader reader))
run ["write-exact", byId, "--confirmed-disposable-card", mark, inspection, accepted, boot, system, confirmed] = do
  (reader, custody) <- exactCustody byId mark
  acceptedTarget <- either H.failH pure (Exact.parseDigest accepted) >>= (`Exact.loadTargetReceipt` inspection)
  digest <- either H.failH pure (Exact.parseDigest confirmed)
  source <- Exact.role2Source digest boot system
  runMediaPhase 2400 (Exact.prepareMedium source custody acceptedTarget (Device.writer reader) (Device.reader reader))
run ["verify-exact-reinserted", byId, "--owner-reinserted-card", mark, receipt, accepted] = do
  (reader, custody) <- exactCustody byId mark
  digest <- either H.failH pure (Exact.parseDigest accepted)
  first <- Exact.loadFirstReceipt digest receipt
  runMediaPhase 1200 (Exact.verifyReinserted Exact.role2Spec custody first (Device.reader reader))
#endif
run _ = H.failH usage

#ifdef linux_HOST_OS
runMediaPhase :: ToJSON a => Int -> IO a -> IO ()
runMediaPhase seconds action = B.putStr =<< supervise (DeadlineMicros (seconds * 1000000)) (Exact.receiptBytes <$> action)

exactCustody :: FilePath -> String -> IO (Exact.ReaderById, Exact.Custody)
exactCustody path mark = do
  reader <- either H.failH pure (Exact.readerById path)
  card <- either H.failH pure (Exact.cardMark mark)
  pure (reader, Exact.Custody reader card)
#endif

main :: IO ()
main = do
  result <- try (getArgs >>= run) :: IO (Either SomeException ())
  case result of
    Left failure -> hPutStrLn stderr (displayException failure) >> exitFailure
    Right () -> pure ()
