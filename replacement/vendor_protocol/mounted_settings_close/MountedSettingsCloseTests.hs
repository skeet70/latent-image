module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as M
import Data.List (sort)
import Data.Word (Word8, Word16)
import qualified Replacement.PowerLifecycle.Area2Oracle as A
import qualified Replacement.RecordStore.Model as R
import Replacement.RecordStore.Hardware (hardware)
import System.Directory (createDirectory, doesPathExist, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), dropTrailingPathSeparator, takeFileName)
import System.IO (hClose, openTempFile)
import System.Process (proc, readCreateProcessWithExitCode)

check :: String -> Bool -> IO ()
check label passed = unless passed (putStrLn ("FAIL: " ++ label) >> exitFailure)
runTool :: FilePath -> [String] -> IO String
runTool tool args = do
  (code, out, err) <- readCreateProcessWithExitCode (proc tool args) ""
  check (takeFileName tool ++ " " ++ unwords args ++ ": " ++ out ++ err) (code == ExitSuccess)
  pure out
withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "mounted-settings-close"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

makeOldFrame :: FilePath -> FilePath -> IO ()
makeOldFrame ffmpeg path = do
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=1",
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  pure ()

makeCaptureInput :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
makeCaptureInput ffmpeg rgb compact full = do
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=416x304:rate=1",
         "-frames:v", "1", "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo", rgb]
  forM_ [(compact, "setsar=1"), (full, "scale=4896:2760,setsar=1")] $ \(reference, transform) -> do
    _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "rawvideo", "-pixel_format", "rgb24",
           "-video_size", "416x304", "-framerate", "1", "-i", rgb, "-vf", transform,
           "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", "-f", "image2pipe", reference]
    pure ()

decodeRgb :: FilePath -> FilePath -> IO B.ByteString
decodeRgb ffmpeg path = do
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", path ++ ".rgb"]
  B.readFile (path ++ ".rgb")

-- Ordinary active-bank fields in property_service/src/property_table.rs:
-- 0xfa 0x288c353 -> bank 0x46 bits 5..7 NORMAL (1),
-- 0xf9 0x24fa253 -> bank 0x7d bits 5..6 aspect 1/2,
-- 0xf6 0x20de253 -> bank 0x6f bits 5..6 size 0,
-- 0x1d 0x500253 -> bank 0x80 bits 5..6 JPEG (0),
-- 0x08 0x13a17a -> bank 0x9d bit 7 CONT (0).
-- Body starts at bank +0x10. Seed low neighbor bits distinctly, and build
-- the expected changed backing independently of the observed close payload.
seedBacking :: B.ByteString
seedBacking = header 7 <> ordinary <> B.pack [0x21..0x38] <> B.replicate (0x19a - 0x140) 0x6d
  where
    ordinary = R.replace 0x6d (B.singleton 0x35) (R.replace 0x36 (B.singleton 0x35) (B.replicate 0x118 0x15))
header :: Word16 -> B.ByteString
header file = checksumHeader (R.half file <> R.half 100 <> B.replicate 10 0x35 <> B.singleton 0xaa)
checksumHeader :: B.ByteString -> B.ByteString
checksumHeader first = first <> B.singleton (negate (B.foldl' (+) 0 first))

coldSeed :: B.ByteString
coldSeed = checksumHeader (R.half 41 <> R.half 321 <> B.replicate 10 0x6b <> B.singleton 0xaa)
           <> B.replicate (0x19a - 16) 0x6b
expectedBacking :: Bool -> B.ByteString
expectedBacking changed
  | changed = R.replace 0 (header 8) (R.replace 0x7d (B.singleton 0x55) seedBacking)
  | otherwise = seedBacking

version :: A.Version
version = A.Version 1 80
priorRecord :: A.Record
priorRecord = A.Record sealed
  where
    template = A.Record (R.replace 0 (R.half 0x31) (B.replicate 512 0x9a))
    (_, A.Record prepared) = A.prepare version (A.Backing seedBacking) template
    (_, sealed) = hardware R.Prepare R.Hardware2 prepared

geometry :: R.Geometry
geometry = R.geometry R.Kind2
priorMedium :: R.Medium
priorMedium = R.putBank geometry R.Bank0 (recordBytes priorRecord <> B.replicate (R.blockBytes - 512) 0xff) (R.Medium M.empty)
  where recordBytes (A.Record bytes) = bytes
mediumBytes :: R.Medium -> B.ByteString
mediumBytes medium = R.bankBytes geometry R.Bank0 medium <> R.bankBytes geometry R.Bank1 medium

oracle :: Bool -> Bool -> A.Observation
oracle changed refused = A.observe (A.Input priorRecord priorRecord (A.Backing (expectedBacking changed)) version
   [A.Save A.Close] priorMedium (if refused then R.FailRequest (R.PersistenceStep 0) else R.NoFault) False)

-- Independent extra configuration bytes. Two populated pages in different
-- banks establish the newer bank; only its following erased page may change.
extraPage :: Word8 -> Word8 -> B.ByteString
extraPage sequenceByte fill = B.pack [sequenceByte, 0, 0, 0] <> B.replicate (0x800 - 4) fill
priorExtra :: B.ByteString
priorExtra = bank (extraPage 0x10 0x27) <> bank (extraPage 0x29 0x4d)
  where bank page = page <> B.replicate (0x20000 - 0x800) 0xff
expectedExtra :: Bool -> Bool -> B.ByteString
expectedExtra dirty refused
  | dirty && not refused = R.replace (0x20000 + 0x800)
      (R.replace 0x14 (B.singleton 0x93) (extraPage 0x2a 0x4d)) priorExtra
  | otherwise = priorExtra

readHalf :: B.ByteString -> Int -> Word16
readHalf bytes offset = fromIntegral (B.index bytes offset) + 256 * fromIntegral (B.index bytes (offset + 1))
body :: B.ByteString -> B.ByteString
body = B.take 0x118 . B.drop 0x28

verifyCard :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> B.ByteString -> (Int, Int) -> FilePath -> IO ()
verifyCard mdir mcopy ffmpeg ffprobe card old jpeg expectedRgb (width, height) destination = do
  listing <- runTool mdir ["-i", card, "-b", "::/DCIM/100_FUJI"]
  check "independent mtools lists exactly the retained old and successfully closed new JPEG"
    (sort (map takeFileName (lines listing)) == ["DSCF0007.JPG", "DSCF0008.JPG"])
  _ <- runTool mcopy ["-i", card, "::/DCIM/100_FUJI/DSCF0007.JPG", destination ++ ".old"]
  oldBytes <- B.readFile old
  retainedBytes <- B.readFile (destination ++ ".old")
  check "old JPEG bytes remain intact" (retainedBytes == oldBytes)
  _ <- runTool mcopy ["-i", card, "::/DCIM/100_FUJI/DSCF0008.JPG", destination]
  expected <- B.readFile jpeg
  actual <- B.readFile destination
  check "independent mtools output equals separately encoded reference JPEG" (actual == expected)
  actualRgb <- decodeRgb ffmpeg destination
  check "independent decoded output pixels and dimensions match" (actualRgb == expectedRgb && B.length actualRgb == width * height * 3)
  dimensions <- runTool ffprobe ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
                                  "-of", "csv=p=0:s=x", destination]
  check "independent ffprobe extracted JPEG both axes" (words dimensions == [show width ++ "x" ++ show height])
  putStrLn ("independent mtools retained DSCF0007.JPG and extracted DSCF0008.JPG exactly; FFmpeg decoded RGB matches; ffprobe " ++ show width ++ "x" ++ show height)

-- Independent synthetic RAF container with an embedded different JPEG, not
-- sensor data or a camera encoder. Both supplied members are immutable.
verifyPreparedQuality :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
verifyPreparedQuality probe mdir mcopy root original seed jpeg old = do
  let raf = root </> "prepared-quality.raf"
      orientedJpeg = root </> "prepared-quality-oriented.jpg"
      saved = root </> "prepared-quality.img"
      retained = root </> "prepared-quality.header"
      expected = [("DSCF0007.JPG", old), ("DSCF0008.JPG", orientedJpeg), ("DSCF0009.JPG", orientedJpeg),
                  ("DSCF0010.RAF", raf), ("DSCF0011.JPG", orientedJpeg), ("DSCF0011.RAF", raf),
                  ("DSCF0012.JPG", orientedJpeg), ("DSCF0013.JPG", orientedJpeg), ("DSCF0014.JPG", orientedJpeg), ("DSCF0014.RAF", raf)]
      -- Synthetic little-endian IFD0 with exactly one SHORT orientation tag.
      oriented value bytes = B.take 2 bytes <> B.pack
        [255,225,0,34,69,120,105,102,0,0,73,73,42,0,8,0,0,0,
         1,0,18,1,3,0,1,0,0,0,value,0,0,0,0,0,0,0] <> B.drop 2 bytes
  B.writeFile orientedJpeg . oriented 6 =<< B.readFile jpeg
  oldJpeg <- oriented 8 <$> B.readFile old
  B.writeFile raf (B.concat
    [ B.pack [70,85,74,73,70,73,76,77,67,67,68,45,82,65,87,32]
    , B.replicate (0x54 - 16) 0
    , L.toStrict (BB.toLazyByteString (BB.word32BE 525 <> BB.word32BE (fromIntegral (B.length oldJpeg))))
    , B.replicate (525 - 0x5c) 0xd3, oldJpeg, B.pack [0x31,0x55,0x72,0xcc] ])
  before <- B.readFile original
  runTool probe ["prepared-quality", original, orientedJpeg, raf, seed, saved, retained] >>= putStr
  folders <- runTool mdir ["-i", saved, "-b", "::/DCIM"]
  check "only original numbered directory" (map (takeFileName . dropTrailingPathSeparator) (lines folders) == ["100_FUJI"])
  listing <- runTool mdir ["-i", saved, "-b", "::/DCIM/100_FUJI"]
  check "exact applied quality membership inventory (includes partial primary only)" (sort (map takeFileName (lines listing)) == sort (map fst expected))
  forM_ expected $ \(name, supplied) -> do
    let extracted = root </> ("prepared-quality-" ++ name)
    _ <- runTool mcopy ["-i", saved, "::/DCIM/100_FUJI/" ++ name, extracted]
    check ("independent exact prepared member " ++ name) =<< ((==) <$> B.readFile supplied <*> B.readFile extracted)
  check "independently retained exact numbered header" . (== header 14) =<< B.readFile retained
  runTool probe ["prepared-quality-unresolved", original, orientedJpeg, raf, seed] >>= putStr
  check "original FAT image unchanged" . (== before) =<< B.readFile original
  putStrLn "independent prepared quality mtools: 10 exact files, 8 numeric objects; original card unchanged and retained header 100-0014"

cpuSide :: Int
cpuSide = 1664
cpuColors :: [[Word8]]
cpuColors = [[24,80,200], [200,64,24], [32,192,80], [176,48,168]]
cpuRaster :: B.ByteString
cpuRaster = B.concat [B.concat (replicate half (row (take 2 cpuColors))),
                      B.concat (replicate half (row (drop 2 cpuColors)))]
  where
    half = cpuSide `div` 2
    row = B.concat . map (B.concat . replicate half . B.pack)

-- Independent length-bearing JPEG header walk, ending at the first SOS.
jpegHeaderSegments :: B.ByteString -> Maybe [(Word8, B.ByteString)]
jpegHeaderSegments bytes
  | B.take 2 bytes /= B.pack [255,216] || B.drop (B.length bytes - 2) bytes /= B.pack [255,217] = Nothing
  | otherwise = walk (B.drop 2 bytes)
  where
    walk remaining
      | B.length remaining < 4 || B.head remaining /= 255 = Nothing
      | size < 2 || B.length remaining < size + 2 = Nothing
      | marker == 0xda = Just []
      | otherwise = ((marker, B.take (size - 2) (B.drop 4 remaining)) :) <$> walk (B.drop (size + 2) remaining)
      where
        marker = B.index remaining 1
        size = 256 * fromIntegral (B.index remaining 2) + fromIntegral (B.index remaining 3)

-- Independently walk TIFF directories and resolve typed values by offsets
-- relative to the TIFF signature, not the JPEG or APP segment.
cpuExif :: [(Word8, B.ByteString)] -> Maybe ([Word8], Int, (Int, Int), (Int, Int), Int)
cpuExif segments = do
  [app] <- pure [s | (0xe1,s) <- segments, B.take 6 s == B.pack [69,120,105,102,0,0]]
  let tiff = B.drop 6 app
      extent offset size | offset >= 0 && size >= 0 && offset <= B.length tiff - size =
                             Just (B.take size (B.drop offset tiff))
                         | otherwise = Nothing
      little b = B.foldr (\v acc -> fromIntegral v + 256 * acc) 0 b :: Int
      readInt offset size = little <$> extent offset size
      directory offset = do
        count <- readInt offset 2
        _ <- extent (offset + 2) (12 * count + 4)
        mapM (\i -> do
          let pos = offset + 2 + i * 12
          tag <- readInt pos 2
          kind <- readInt (pos+2) 2
          n <- readInt (pos+4) 4
          value <- readInt (pos+8) 4
          pure (tag,(kind,n,value))) [0..count-1]
      typed dir tag kind count = do
        (k,n,v) <- lookup tag dir
        if (k,n) == (kind,count) then Just v else Nothing
      rational dir tag = do
        offset <- typed dir tag 5 1
        (,) <$> readInt offset 4 <*> readInt (offset+4) 4
  if B.take 4 tiff /= B.pack [73,73,42,0] then Nothing else do
    ifd <- readInt 4 4 >>= directory
    orientation <- typed ifd 0x112 3 1
    exif <- typed ifd 0x8769 4 1 >>= directory
    date <- typed exif 0x9003 2 20 >>= flip extent 20
    time <- rational exif 0x829a
    aperture <- rational exif 0x829d
    iso <- typed exif 0x8827 3 1
    pure (B.unpack date, orientation, time, aperture, iso)

cpuDate :: String -> [Word8]
cpuDate text = map (fromIntegral . fromEnum) text ++ [0]

verifyCpuJpeg :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
verifyCpuJpeg probe mdir mcopy ffmpeg ffprobe root original old = do
  let rgb = root </> "cpu-source.rgb"
      seed = root </> "cpu-s-square-backing"
      saved = root </> "cpu-jpeg.img"
      retained = root </> "cpu-jpeg.header"
      normal = root </> "cpu-normal-produced.jpg"
      fine = root </> "cpu-fine-produced.jpg"
      -- Independent stored S=2, aspect 1:1=3, ordinary N/JPEG seed.
      smallSeed = R.replace 0x6f (B.singleton 0x55) (R.replace 0x7d (B.singleton 0x75) seedBacking)
  B.writeFile seed smallSeed
  B.writeFile rgb cpuRaster
  before <- B.readFile original
  runTool probe ["cpu-jpeg", original, rgb, seed, saved, retained, normal, fine] >>= putStr
  listing <- runTool mdir ["-i", saved, "-b", "::/DCIM/100_FUJI"]
  check "CPU codec success and all refusals: exact JPEG-only inventory" (sort (map takeFileName (lines listing)) == ["DSCF0007.JPG", "DSCF0008.JPG", "DSCF0009.JPG"])
  _ <- runTool mcopy ["-i", saved, "::/DCIM/100_FUJI/DSCF0007.JPG", root </> "cpu-old.jpg"]
  check "old CPU fixture frame retained exactly" =<< ((==) <$> B.readFile old <*> B.readFile (root </> "cpu-old.jpg"))
  forM_ [("N75", "DSCF0008.JPG", normal, 8), ("F90", "DSCF0009.JPG", fine, 3)] $ \(profile, name, produced, expectedDc) -> do
    let extracted = root </> ("cpu-extracted-" ++ name)
    _ <- runTool mcopy ["-i", saved, "::/DCIM/100_FUJI/" ++ name, extracted]
    actual <- B.readFile extracted
    check (profile ++ ": independent extraction equals actual returned producer extent") . (== actual) =<< B.readFile produced
    segments <- maybe (putStrLn "FAIL: CPU JPEG header segment layout" >> exitFailure) pure (jpegHeaderSegments actual)
    let expectedExif = if profile == "N75"
          then (cpuDate "2024:02:29 12:34:56", 1, (2,250), (28,10), 200)
          else (cpuDate "2025:03:01 01:02:03", 1, (1,500), (56,10), 800)
    check (profile ++ ": exact independent EXIF DateTimeOriginal, Orientation, ExposureTime, FNumber, ISO")
      (cpuExif segments == Just expectedExif)
    check (profile ++ ": literal baseline SOF, both axes and fixed 4:2:0 sampling")
      (maybe False (\sof -> B.length sof == 15 && B.take 6 sof == B.pack [8,6,128,6,128,3] &&
          map (B.index sof) [7,10,13] == [34,17,17]) (lookup 0xc0 segments))
    -- Annex K luminance DC 16 at software quality 75 / 90 scales to 8 / 3.
    check (profile ++ ": independent DQT luminance DC distinguishes profile")
      ((B.take 2 <$> lookup 0xdb segments) == Just (B.pack [0, expectedDc]))
    dimensions <- runTool ffprobe ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
                                    "-of", "csv=p=0:s=x", extracted]
    check (profile ++ ": independently parsed dimensions") (words dimensions == ["1664x1664"])
    decoded <- decodeRgb ffmpeg extracted
    check (profile ++ ": full decoded RGB raster shape") (B.length decoded == cpuSide * cpuSide * 3)
    let centres = [(416,416), (1248,416), (416,1248), (1248,1248)]
        differences = [abs (fromIntegral (B.index decoded ((y + dy) * cpuSide * 3 + (x + dx) * 3 + channel)) - fromIntegral expected) :: Int
                       | ((x,y), color) <- zip centres cpuColors, dx <- [-8..7], dy <- [-8..7], (channel, expected) <- zip [0..2] color]
        maxError = maximum differences
    -- Preset loss-aware bound for flat interior blocks, allowing ordinary
    -- RGB/YCbCr rounding, DC quantization and independent decoder rounding.
    check (profile ++ ": all four interior 16x16 RGB patches, each channel") (maxError <= 6)
    putStrLn ("independent CPU JPEG " ++ profile ++ ": exact extracted " ++ show (B.length actual) ++
              " bytes; DQT luma DC " ++ show expectedDc ++ "; full decode 1664x1664; 4 interior RGB patches, max channel error " ++ show maxError)
  check "software profiles produce distinct bytes" =<< ((/=) <$> B.readFile normal <*> B.readFile fine)
  check "CPU JPEG exact retained header 100-0009" . (== header 9) =<< B.readFile retained
  check "original CPU source RGB unchanged" . (== cpuRaster) =<< B.readFile rgb
  check "original card unchanged" . (== before) =<< B.readFile original
  putStrLn "independent CPU JPEG mtools: 3 exact files including original, retained header 100-0009"

data Diagnostics = Off | On | Overflow deriving (Eq)

diagnosticModes :: String -> [Diagnostics]
diagnosticModes scenario
  | scenario `elem` ["output-deferred", "ack-refused"] = [Off, On, Overflow]
  | otherwise = [Off]

diagnosticSuffix :: Diagnostics -> String
diagnosticSuffix Off = ""
diagnosticSuffix On = "-diagnostics"
diagnosticSuffix Overflow = "-overflow"

diagnosticArgs :: Diagnostics -> FilePath -> [String]
diagnosticArgs Off _ = []
diagnosticArgs On path = ["--diagnostics", "4", path]
diagnosticArgs Overflow path = ["--diagnostics", "1", path]

completeTrace :: [String] -> [String] -> Bool
completeTrace expected actual =
  actual == ("clock=none retained=" ++ show (length expected) ++ " dropped=0 complete=true") : expected

verifyDiagnostics :: FilePath -> String -> Diagnostics -> [FilePath] -> IO ()
verifyDiagnostics root scenario mode endpoints = do
  let stem selected = root </> (scenario ++ diagnosticSuffix selected)
      tracePath = stem mode ++ "-close-trace"
      expected = case scenario of
        "output-deferred" ->
          [ "owner=1 operation=1 seq=1 begin Published Saving"
          , "owner=1 operation=1 seq=2 dispatch Deferred Saving"
          , "owner=1 operation=1 seq=3 dispatch Published Saving"
          , "owner=1 operation=1 seq=4 delivery Consumed Waiting"
          ]
        "ack-refused" ->
          [ "owner=1 operation=1 seq=1 begin Published Saving"
          , "owner=1 operation=1 seq=2 dispatch PublicationRefused Saving"
          ]
        _ -> []
  case mode of
    Off -> check (scenario ++ ": OFF creates no diagnostic sidecar") . not =<< doesPathExist tracePath
    _ -> do
      forM_ endpoints $ \suffix -> do
        baseline <- B.readFile (stem Off ++ suffix)
        actual <- B.readFile (stem mode ++ suffix)
        check (scenario ++ diagnosticSuffix mode ++ ": OFF-equal complete endpoint " ++ suffix) (actual == baseline)
      trace <- lines <$> readFile tracePath
      if mode == On then do
        check (scenario ++ ": complete diagnostic chronology") (completeTrace expected trace)
        putStrLn (scenario ++ ": diagnostics complete; all six endpoints OFF-equal; clock=none; events=" ++ show (length expected))
      else do
        full <- lines <$> readFile (stem On ++ "-close-trace")
        let dropped = length expected - 1
        check (scenario ++ ": overflow preserves exact ON prefix and dropped count")
          (trace == ["clock=none retained=1 dropped=" ++ show dropped ++ " complete=false"] ++ take 1 (drop 1 full))
        check (scenario ++ ": incomplete trace cannot establish chronology") (not (completeTrace expected trace))
        putStrLn (scenario ++ ": diagnostics overflow; all six endpoints OFF-equal; retained=1 dropped=" ++ show dropped ++ "; chronology refused")
      mapM_ putStrLn trace

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, ffmpeg, ffprobe] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        jpeg = root </> "reference.jpg"
        fullJpeg = root </> "reference-full.jpg"
        rgb = root </> "capture.rgb"
        oldJpeg = root </> "DSCF0007.JPG"
        seed = root </> "initial-backing"
        prior = root </> "prior-medium"
        extraIn = root </> "prior-extra-medium"
        A.Record priorBytes = priorRecord
    makeOldFrame ffmpeg oldJpeg
    makeCaptureInput ffmpeg rgb jpeg fullJpeg
    expectedRgb <- decodeRgb ffmpeg jpeg
    _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    _ <- runTool mcopy ["-i", original, oldJpeg, "::/DCIM/100_FUJI/DSCF0007.JPG"]
    initialCard <- B.readFile original
    check "independently constructed prior area2 CRC/parity valid without correction"
      (hardware R.Check R.Hardware2 priorBytes == (R.Accept, priorBytes))
    check "independent prior sequence and distinguishing body/counters" (readHalf priorBytes 0 == 0x31 && readHalf priorBytes 0x24 == 100 && readHalf priorBytes 0x26 == 7 && B.index (body priorBytes) 0x6d == (0x35 :: Word8))
    B.writeFile seed seedBacking
    B.writeFile prior (mediumBytes priorMedium)
    B.writeFile extraIn priorExtra
    verifyPreparedQuality probe mdir mcopy root original seed jpeg oldJpeg
    verifyCpuJpeg probe mdir mcopy ffmpeg ffprobe root original oldJpeg
    let cases = [("changed", True, False, False), ("equal", False, False, False),
           ("geometry-back", False, False, False),
           ("refused", True, True, False), ("extra-refused", True, False, True),
           ("post-refused", True, False, False), ("wire-publication", True, False, False),
           ("wire-post-refused", True, False, False), ("output-deferred", True, False, False),
           ("continuation-deferred", True, False, False), ("recording-rejected", True, False, False),
           ("ack-refused", True, False, False),
           ("barrier-withheld", False, False, False), ("barrier-optional-refused", False, False, False),
           ("barrier-task8-unready", False, False, False), ("barrier-task8-refused", False, False, False),
           ("barrier-task8-consumer-unready", False, False, False),
           ("barrier-task8-unregister-refused", False, False, False),
           ("barrier-task8-callback-refused", False, False, False),
           ("barrier-task8-queue-failed", False, False, False),
           ("barrier-task8-stop-failed", False, False, False),
           ("barrier-task8-receipt-withheld", False, False, False),
           ("barrier-calendar-refused", False, False, False),
           ("release-output-refused", False, False, False), ("release-registration-refused", False, False, False),
           ("release-post-refused", False, False, False), ("release-ignored-statuses", False, False, False),
           ("release-audio-destroy-refused", False, False, False)]
    forM_ [(entry, mode) | entry@(scenario, _, _, _) <- cases, mode <- diagnosticModes scenario] $ \((scenario, changed, refused, extraRefused), mode) -> do
      let configured = scenario == "changed"
          selectedJpeg = if configured then fullJpeg else jpeg
      let runLabel = scenario ++ diagnosticSuffix mode
          cardOut = root </> (runLabel ++ "-card.img")
          mediumOut = root </> (runLabel ++ "-medium")
          retainedOut = root </> (runLabel ++ "-retained-header")
          readbackOut = root </> (runLabel ++ "-fresh-record")
          extraOut = root </> (runLabel ++ "-extra-medium")
          coldOut = root </> (runLabel ++ "-cold-backing")
          tracePath = root </> (runLabel ++ "-close-trace")
          expected = oracle changed refused
          expectedBytes = mediumBytes (A.observedMedium expected)
      putStr =<< runTool probe (["close", scenario, original, selectedJpeg, seed, prior, cardOut, mediumOut, retainedOut, extraIn, extraOut, ffmpeg, rgb] ++ diagnosticArgs mode tracePath)
      actualMedium <- B.readFile mediumOut
      check (scenario ++ ": complete actual medium matches independent Area2Oracle prior+expected effects") (actualMedium == expectedBytes)
      check (scenario ++ ": independent oracle predicts closure and legacy completion")
        (not (A.observedArea2Open expected) && not (A.observedArea3Open expected) && A.returnedStatuses expected == [0])
      check (scenario ++ ": only successful changed close lands new record")
        ((actualMedium /= mediumBytes priorMedium) == (changed && not refused))
      actualExtra <- B.readFile extraOut
      check (scenario ++ ": independent complete extra medium matches expected page/sequence or unchanged prior bytes")
        (actualExtra == expectedExtra changed extraRefused)
      let landed = changed && not refused
          expectedBody = B.take 0x118 (B.drop 0x10 (expectedBacking landed))
          expectedHeader = B.take 16 (expectedBacking changed)
      putStr =<< runTool probe ["readback", mediumOut, retainedOut, readbackOut, coldOut, "accepted",
                                if landed then "2" else "1", if changed then "8" else "7"]
      actualRecord <- B.readFile readbackOut
      let (valid, _) = R.readLatest R.OmitRecoveryCount hardware (R.initialStore R.Kind2 (A.observedMedium expected) R.NoFault R.Hardware2)
      expectedRecord <- case valid of
        Just latest -> pure (R.validRecord latest)
        Nothing -> ioError (userError "independent oracle lost latest record")
      check (scenario ++ ": fresh service/cache returns oracle latest record exactly") (actualRecord == expectedRecord)
      restored <- B.readFile coldOut
      check (scenario ++ ": actual cold live header/body independently restored; no unowned bytes overwritten")
        (restored == expectedHeader <> expectedBody <> B.drop 0x128 coldSeed)
      check (scenario ++ ": body independently expected byte-for-byte; DCF directory/file and sequence readback")
        (body actualRecord == expectedBody && readHalf actualRecord 0x24 == 100 &&
         readHalf actualRecord 0x26 == (if landed then 8 else 7) && readHalf actualRecord 0 == (if landed then 0x32 else 0x31))
      retained <- B.readFile retainedOut
      check (scenario ++ ": actual driver-retained header independently accepted; record refusal cannot roll it back")
        (retained == expectedHeader)
      if changed then do
        referenceRgb <- if configured then decodeRgb ffmpeg fullJpeg else pure expectedRgb
        let dimensions = if configured then (4896, 2760) else (416, 304)
        verifyCard mdir mcopy ffmpeg ffprobe cardOut oldJpeg selectedJpeg referenceRgb dimensions (root </> (runLabel ++ "-extracted.jpg"))
      else check "equal control creates no new card file or modification" . (== initialCard) =<< B.readFile cardOut
      putStrLn (scenario ++ ": independent ordered-close medium/record, extra page, body, sequence, DCF pair and JPEG evidence matched")
      verifyDiagnostics root scenario mode ["-card.img", "-medium", "-extra-medium", "-retained-header", "-fresh-record", "-cold-backing"]
    let unresolvedCard = root </> "unresolved-card.img"
        unresolvedMedium = root </> "unresolved-medium"
        unresolvedHeader = root </> "unresolved-header"
        unresolvedExtra = root </> "unresolved-extra"
        unresolvedArgs = ["close", "retirement-unresolved", original, fullJpeg, seed, prior, unresolvedCard, unresolvedMedium,
                          unresolvedHeader, extraIn, unresolvedExtra, ffmpeg, rgb]
        unresolvedOutputs = [unresolvedCard, unresolvedMedium, unresolvedHeader, unresolvedExtra]
        unsupportedTrace = root </> "unresolved-close-trace"
    putStr =<< runTool probe unresolvedArgs
    forM_ unresolvedOutputs $ \output ->
      check "unresolved mounted retirement does not produce a Close output" . not =<< doesPathExist output
    (unsupported, _, _) <- readCreateProcessWithExitCode (proc probe (unresolvedArgs ++ diagnosticArgs On unsupportedTrace)) ""
    check "diagnostics outside admitted Close cases explicitly refuses" (unsupported /= ExitSuccess)
    forM_ (unsupportedTrace : unresolvedOutputs) $ \output ->
      check "refused diagnostic admission publishes no output" . not =<< doesPathExist output
    let emptyMedium = root </> "empty-area2-medium"
        validHeader = header 7
        badMarker = checksumHeader (R.replace 14 (B.singleton 0x55) (B.take 15 validHeader))
        badChecksum = R.replace 15 (B.singleton (B.index validHeader 15 + 1)) validHeader
    B.writeFile emptyMedium (B.replicate (2 * R.blockBytes) 0xff)
    forM_ [("bad-marker", prior, badMarker, priorBytes),
           ("bad-checksum", prior, badChecksum, priorBytes),
           ("empty", emptyMedium, validHeader, B.replicate 512 0x5b)] $ \(scenario, mediumIn, retained, expectedRecord) -> do
      let headerIn = root </> (scenario ++ "-header")
          recordOut = root </> (scenario ++ "-record")
          coldOut = root </> (scenario ++ "-cold-backing")
      B.writeFile headerIn retained
      beforeMedium <- B.readFile mediumIn
      putStr =<< runTool probe ["readback", mediumIn, headerIn, recordOut, coldOut, scenario, "-", "-"]
      check (scenario ++ ": independent read result preserved or missing record stays outside accepted arm") . (== expectedRecord) =<< B.readFile recordOut
      check (scenario ++ ": rejected gate did not replace live header/body or synthesize defaults") . (== coldSeed) =<< B.readFile coldOut
      check (scenario ++ ": source record medium unchanged") . (== beforeMedium) =<< B.readFile mediumIn
      check (scenario ++ ": source retained header unchanged") . (== retained) =<< B.readFile headerIn
    check "independent source card unchanged" . (== initialCard) =<< B.readFile original
    check "independent prior medium unchanged" . (== mediumBytes priorMedium) =<< B.readFile prior
    check "independent prior extra medium unchanged" . (== priorExtra) =<< B.readFile extraIn
    check "source backing seed unchanged" . (== seedBacking) =<< B.readFile seed
