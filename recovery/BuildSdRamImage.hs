{-# LANGUAGE OverloadedStrings #-}
module Main where

import BootCard (configBytes)
import Control.Exception (SomeException, bracket, displayException, try)
import Control.Monad (forM, unless)
import Data.Aeson (Value (..), encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (isPrefixOf)
import FirmwareComponents (DecoderExecutable (..))
import qualified FujiAF.Host as H
import Numeric (showHex)
import RecoveryFirmware (Firmware (..), FirmwareDigest (..), readFirmware, resolve)
import SdRamImage
import System.Directory (canonicalizePath, createDirectory, removeDirectoryRecursive)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>), addTrailingPathSeparator, takeDirectory, takeFileName)
import System.IO (hPutStrLn, stderr)

usage :: String
usage = unlines
  [ "usage: build-sd-ram-image FFLZD build OFFICIAL_DAT [--candidate DAT] PRIVATE_DATA_SUBDIRECTORY"
  , "       build-sd-ram-image FFLZD compare-fujimod OFFICIAL_DAT FUJIMOD_FFBOOT FUJIMOD_FFSYS PRIVATE_DATA_SUBDIRECTORY"
  , "       build-sd-ram-image FFLZD compare-ram FFBOOT RAM_DUMP FUNCTION_RANGES_TSV OUTPUT_JSON [BANK_SECTIONS]"
  , "       build-sd-ram-image FFLZD add-failure-codes PARENT_FFBOOT RECORD_FAILURE_BIN [--force 1..5] PRIVATE_DATA_SUBDIRECTORY"
  ]

privateOutput :: FilePath -> IO FilePath
privateOutput given = do
  output <- resolve given
  root <- resolve "private-data" >>= canonicalizePath
  parent <- canonicalizePath (takeDirectory output)
  H.ensure (takeFileName output `notElem` ["", ".", ".."] && addTrailingPathSeparator root `isPrefixOf` addTrailingPathSeparator parent) "output must be a new directory beneath private-data"
  createDirectory output
  pure output

withWork :: FilePath -> (FilePath -> IO a) -> IO a
withWork output = bracket (createDirectory work >> pure work) removeDirectoryRecursive
  where work = output </> "work"

admit :: OfficialDat -> Firmware -> IO Admitted
admit official input = either (H.failH . refusalText) pure (admitInput (officialFirmware official) input)

hexWord :: Integral a => a -> String
hexWord value = "0x" ++ showHex (toInteger value) ""

datValue :: Firmware -> Value
datValue firmware = let FirmwareDigest digest = firmwareDigest firmware in object ["path" .= firmwarePath firmware, "sha256" .= digest]

build :: DecoderExecutable -> FilePath -> Maybe FilePath -> FilePath -> IO ()
build decoder officialPath candidatePath outArg = do
  official <- readOfficialDat officialPath
  input <- maybe (pure (officialFirmware official)) readFirmware candidatePath
  admitted <- admit official input
  output <- privateOutput outArg
  image <- withWork output $ \work -> composeSdRamImage decoder work Production official admitted
  config <- powerHoldSystemConfig official
  let ffboot = renderImage image
      ffsys = configBytes config
  bootDigest <- H.sha256 ffboot
  sysDigest <- H.sha256 ffsys
  regions <- forM (imagePlacements image) $ \placement -> do
    digest <- H.sha256 (placementBytes placement)
    pure (object
      [ "region" .= show (placementName placement), "address" .= hexWord (placementAddress placement)
      , "bytes" .= B.length (placementBytes placement), "source" .= show (placementSource placement), "sha256" .= digest ])
  let manifest = object
        [ "schema" .= (1 :: Int)
        , "route" .= ("a0: stock first boot record with NAND loads skipped, preloaded flag set" :: String)
        , "official_dat" .= datValue (officialFirmware official)
        , "input_dat" .= datValue input
        , "input_changed_components" .= map show (admittedChanged admitted)
        , "ffboot" .= object ["bytes" .= B.length ffboot, "sha256" .= bootDigest]
        , "ffsys" .= object ["bytes" .= B.length ffsys, "sha256" .= sysDigest]
        , "patches" .= map patchValue (imagePatches image)
        , "regions" .= regions
        , "bank_record" .= fmap (\bank -> object
            [ "load" .= hexWord (bankLoad bank), "bytes" .= bankLength bank, "crc32" .= hexWord (bankCrc bank)
            , "build_id" .= hexWord (bankBuildId bank), "bss" .= [hexWord (bankBssBegin bank), hexWord (bankBssEnd bank)] ]) (imageBank image)
        ]
  B.writeFile (output </> "ffboot.bin") ffboot
  B.writeFile (output </> "ffsys.bin") ffsys
  BL.writeFile (output </> "manifest.json") (encode manifest <> "\n")
  putStrLn ("input components changed from official: " ++ unwords (map show (admittedChanged admitted)))
  putStrLn (output </> "ffboot.bin" ++ ": " ++ show (B.length ffboot) ++ " bytes, sha256 " ++ bootDigest)
  putStrLn (output </> "ffsys.bin" ++ ": " ++ show (B.length ffsys) ++ " bytes, sha256 " ++ sysDigest)
  putStrLn "No camera, card or USB I/O was performed."

stubRange :: (Int,Int)
stubRange = (0x103000,0x1031d8)

compareFujimod :: DecoderExecutable -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
compareFujimod decoder officialPath ffbootPath ffsysPath outArg = do
  official <- readOfficialDat officialPath
  stub <- readMarkerStub ffbootPath
  fujiBoot <- H.readRegular (32*1024*1024) =<< resolve ffbootPath
  fujiSys <- H.readRegular 4096 =<< resolve ffsysPath
  admitted <- admit official (officialFirmware official)
  output <- privateOutput outArg
  (comparison,production) <- withWork output $ \work -> do
    fujimodMode <- composeSdRamImage decoder work (FujiModComparison stub) official admitted
    stockOnly <- composeSdRamImage decoder work Production official admitted
    pure (renderImage fujimodMode,renderImage stockOnly)
  ffsys <- configBytes <$> powerHoldSystemConfig official
  comparisonDigest <- H.sha256 comparison
  sysDigest <- H.sha256 ffsys
  productionDigest <- H.sha256 production
  fujiBootDigest <- H.sha256 fujiBoot
  fujiSysDigest <- H.sha256 fujiSys
  let bootEqual = comparison == fujiBoot
      sysEqual = ffsys == fujiSys
      differences = byteDifferences production fujiBoot
      inStub (offset,_,_) = offset >= fst stubRange && offset < snd stubRange
      listed = filter (not . inStub) differences
      report = unlines $
        [ "FujiMod ffboot.bin " ++ fujiBootDigest
        , "FujiMod ffsys.bin  " ++ fujiSysDigest
        , "comparison-mode ffboot.bin " ++ comparisonDigest ++ (if bootEqual then " equal" else " DIFFERS")
        , "production ffsys.bin       " ++ sysDigest ++ (if sysEqual then " equal" else " DIFFERS")
        , "production ffboot.bin      " ++ productionDigest
        , "production vs FujiMod ffboot.bin: " ++ show (length differences) ++ " differing bytes, "
            ++ show (length differences - length listed) ++ " of them in the marker stub [" ++ hexWord (fst stubRange) ++ "," ++ hexWord (snd stubRange) ++ ")"
        , "offset production fujimod"
        ] ++ [hexWord offset ++ " " ++ byte ours ++ " " ++ byte theirs | (offset,ours,theirs) <- listed]
      byte value = let text = showHex value "" in replicate (2 - length text) '0' ++ text
  unless (B.length production == B.length fujiBoot) (H.failH "production and FujiMod images differ in length")
  writeFile (output </> "self-check.txt") report
  BL.writeFile (output </> "self-check.json") (encode (object
    [ "official_dat" .= datValue (officialFirmware official)
    , "fujimod_ffboot_sha256" .= fujiBootDigest, "fujimod_ffsys_sha256" .= fujiSysDigest
    , "comparison_ffboot_sha256" .= comparisonDigest, "ffsys_sha256" .= sysDigest
    , "ffboot_equal" .= bootEqual, "ffsys_equal" .= sysEqual
    , "production_ffboot_sha256" .= productionDigest
    , "production_differing_bytes" .= length differences
    , "production_differing_outside_stub" .= [object ["offset" .= hexWord offset, "production" .= byte ours, "fujimod" .= byte theirs] | (offset,ours,theirs) <- listed]
    ]) <> "\n")
  putStr report
  unless (bootEqual && sysEqual) (H.failH "self-check failed: the comparison mode does not reproduce FujiMod's files")
  putStrLn "self-check passed. No camera, card or USB I/O was performed."

-- | Compares a RAM dump with the image it started from over the decomp's function ranges and
-- the bank record up to its first writable section (BANK_SECTIONS, the bank's `llvm-readelf -S`
-- text); exits nonzero when a code byte differs.
compareRam :: FilePath -> FilePath -> FilePath -> FilePath -> Maybe FilePath -> IO ()
compareRam imagePath ramPath rangesPath outPath sectionsPath = do
  image <- H.readRegular (32*1024*1024) =<< resolve imagePath
  ram <- H.readRegular (32*1024*1024) =<< resolve ramPath
  rangeText <- H.readRegular (64*1024*1024) =<< resolve rangesPath
  functions <- either H.failH pure (parseFunctionRanges rangeText)
  writable <- maybe (pure []) (\path -> either H.failH pure . parseWritableSections =<< H.readRegular (16*1024*1024) =<< resolve path) sectionsPath
  let ranges = functions ++ maybe [] pure (bankCodeRange image writable)
  differing <- either H.failH pure (codeDifferences ranges image ram)
  digests <- mapM H.sha256 [image, ram, rangeText]
  let total = length (filter id (B.zipWith (/=) image ram))
      rangeValue range = object ["name" .= rangeName range, "address" .= hexWord (rangeAddress range), "bytes" .= rangeBytes range]
      intact = null differing
  out <- resolve outPath
  BL.writeFile out (encode (object
    [ "image_sha256" .= (digests !! 0), "ram_sha256" .= (digests !! 1), "function_ranges_sha256" .= (digests !! 2)
    , "code_ranges" .= length ranges, "code_bytes" .= sum (map rangeBytes ranges)
    , "bank_record" .= fmap rangeValue (bankCodeRange image writable)
    , "differing_bytes" .= total
    , "code_ranges_differing" .= [object ["range" .= rangeValue (differingRange d), "differing_bytes" .= differingBytes d] | d <- differing]
    , "code_intact" .= intact
    ]) <> "\n")
  putStrLn (show total ++ " differing bytes; " ++ show (length differing) ++ " of " ++ show (length ranges) ++ " code ranges differ")
  unless intact (H.failH "code bytes differ from the image")

-- | Adds the first record's failure codes to a staged `ffboot.bin`; `ffsys.bin` is unchanged by it.
failureCodes :: FilePath -> FilePath -> Maybe RecordFailure -> FilePath -> IO ()
failureCodes parentPath routinePath forced outArg = do
  parent <- H.readRegular (32*1024*1024) =<< resolve parentPath
  routineBytes <- H.readRegular 4096 =<< resolve routinePath
  admitReviewedRoutine routineBytes
  routine <- either H.failH pure (failureRoutine routineBytes)
  admitStockRecord parent
  image <- addFailureCodes routine forced parent
  output <- privateOutput outArg
  digests <- mapM H.sha256 [parent, routineBytes, image]
  B.writeFile (output </> "ffboot.bin") image
  BL.writeFile (output </> "manifest.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "parent_sha256" .= (digests !! 0), "routine_sha256" .= (digests !! 1), "ffboot_sha256" .= (digests !! 2)
    , "forced_failure" .= fmap show forced
    , "patches" .= map patchValue (failurePatches ++ maybe [] (pure . forcedFailurePatch) forced)
    ]) <> "\n")
  putStrLn (output </> "ffboot.bin" ++ ": " ++ show (B.length image) ++ " bytes, sha256 " ++ digests !! 2)
  putStrLn "No camera, card or USB I/O was performed."

blinkCount :: String -> IO RecordFailure
blinkCount text = case lookup text (zip (map show [1 :: Int ..]) [minBound .. maxBound]) of
  Just failure -> pure failure
  Nothing -> H.failH usage

patchValue :: Patch -> Value
patchValue p = object ["address" .= hexWord (patchAddress p), "before" .= hexWord (patchBefore p), "after" .= hexWord (patchAfter p), "purpose" .= show (patchPurpose p)]

run :: [String] -> IO ()
run (decoder:"build":official:"--candidate":candidate:[output]) = build (DecoderExecutable decoder) official (Just candidate) output
run [decoder,"build",official,output] = build (DecoderExecutable decoder) official Nothing output
run [decoder,"compare-fujimod",official,ffboot,ffsys,output] = compareFujimod (DecoderExecutable decoder) official ffboot ffsys output
run [_,"compare-ram",image,ram,ranges,output] = compareRam image ram ranges output Nothing
run [_,"compare-ram",image,ram,ranges,output,sections] = compareRam image ram ranges output (Just sections)
run [_,"add-failure-codes",parent,routine,output] = failureCodes parent routine Nothing output
run [_,"add-failure-codes",parent,routine,"--force",count,output] = blinkCount count >>= \failure -> failureCodes parent routine (Just failure) output
run _ = H.failH usage

main :: IO ()
main = do
  result <- try (getArgs >>= run) :: IO (Either SomeException ())
  case result of
    Left e -> hPutStrLn stderr (displayException e) >> exitFailure
    Right () -> pure ()
