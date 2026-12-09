-- | Builds, checks and writes the SD-boot card of `SdBootCard` for one `//recovery:build-sd-ram-image` output.
module Main (main) where

import Control.Exception (SomeException, displayException, try)
import Control.Monad (forM_, unless, when)
import qualified Data.ByteString as B
import Data.List (isPrefixOf, sort)
import Data.Word (Word64)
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
  [ "usage: prepare-sd-boot-card image SECTORS FFBOOT FFSYS OUTPUT"
  , "       prepare-sd-boot-card verify CARD_OR_PREFIX FFBOOT_SHA256 FFSYS_SHA256"
  , "       prepare-sd-boot-card write BY_ID_DEVICE SECTORS FFBOOT FFBOOT_SHA256 FFSYS FFSYS_SHA256"
  , ""
  , "image writes the card's written prefix for a card of SECTORS 512-byte sectors to the new file OUTPUT."
  , "verify reads a card image, prefix or read-back and requires exactly ffsys.bin and ffboot.bin with the digests."
  , "write checks the device /dev/disk/by-id/... resolves to a removable whole /dev/sdX of exactly SECTORS sectors,"
  , "with 512-byte logical blocks and nothing mounted, writes the prefix and zeros its last 2048 sectors through"
  , "sudo dd, then reads the prefix back and verifies it. Only write touches a device."
  ]

-- | Large enough for a 24 MiB ffboot.bin and the FATs of a 32 GiB card.
prefixLimit :: Int
prefixLimit = 128 * 1024 * 1024

data Inputs = Inputs { inputBoot :: B.ByteString, inputSystem :: B.ByteString }

readInputs :: FilePath -> FilePath -> IO Inputs
readInputs boot system = Inputs <$> H.readRegular (32 * 1024 * 1024) boot <*> H.readRegular 4096 system

sectorsArgument :: String -> IO Word64
sectorsArgument text = case reads text of
  [(value, "")] | value > 0 -> pure value
  _ -> H.failH ("not a sector count: " ++ text)

prefix :: Word64 -> Inputs -> IO B.ByteString
prefix sectors inputs = either H.failH pure $ do
  geometry <- cardGeometry sectors
  files <- sequence [cardFile "ffsys.bin" (inputSystem inputs), cardFile "ffboot.bin" (inputBoot inputs)]
  renderCard geometry files

-- | The card holds exactly ffsys.bin and ffboot.bin, with the expected digests.
verify :: B.ByteString -> String -> String -> IO ()
verify bytes bootDigest systemDigest = do
  entries <- either (H.failH . ("STOP " ++)) pure (readCard bytes)
  unless (sort (map entryName entries) == ["ffboot.bin", "ffsys.bin"] && not (any entryDirectory entries))
    (H.failH ("STOP card holds " ++ unwords (map entryName entries)))
  forM_ entries $ \entry -> do
    digest <- H.sha256 (entryBytes entry)
    let expected = if entryName entry == "ffboot.bin" then bootDigest else systemDigest
    unless (digest == expected) (H.failH ("STOP " ++ entryName entry ++ " sha256 " ++ digest ++ " differs from " ++ expected))
    putStrLn (entryName entry ++ " " ++ show (B.length (entryBytes entry)) ++ " bytes, sha256 " ++ digest)

image :: [String] -> IO ()
image [sectorsText, boot, system, output] = do
  sectors <- sectorsArgument sectorsText
  exists <- doesPathExist output
  when exists (H.failH (output ++ " exists"))
  bytes <- prefix sectors =<< readInputs boot system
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

write :: [String] -> IO ()
write [byId, sectorsText, boot, bootDigest, system, systemDigest] = do
  sectors <- sectorsArgument sectorsText
  inputs <- readInputs boot system
  bootActual <- H.sha256 (inputBoot inputs)
  systemActual <- H.sha256 (inputSystem inputs)
  unless (bootActual == bootDigest && systemActual == systemDigest) (H.failH "STOP input digests differ from the given ones")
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
    verify back bootDigest systemDigest
  putStrLn "PASS card ready: ffsys.bin and ffboot.bin only, digests match"
write _ = H.failH usage

run :: [String] -> IO ()
run ("image" : rest) = image rest
run ["verify", card, bootDigest, systemDigest] = do
  bytes <- withBinaryFile card ReadMode (`B.hGet` prefixLimit)
  verify bytes bootDigest systemDigest
  putStrLn "PASS card holds ffsys.bin and ffboot.bin only, digests match"
run ("write" : rest) = write rest
run _ = H.failH usage

main :: IO ()
main = do
  result <- try (getArgs >>= run) :: IO (Either SomeException ())
  case result of
    Left failure -> hPutStrLn stderr (displayException failure) >> exitFailure
    Right () -> pure ()
