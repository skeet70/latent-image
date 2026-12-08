module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString.Char8 as BC
import qualified Data.ByteString as B
import Data.Char (isDigit, isSpace)
import Data.List (dropWhileEnd, isSuffixOf, sort)
import System.Directory (createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
import System.IO (IOMode (..), SeekMode (..), hClose, hSeek, openTempFile, withBinaryFile)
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
        (root, handle) <- openTempFile temporary "owned-format-mount"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Frame = Frame { filename :: FilePath, width :: Int, height :: Int }
oldFrame :: Frame
oldFrame = Frame "DSCF0999.JPG" 320 240
frames :: [Frame]
frames = [Frame "DSCF0001.JPG" 448 336, Frame "DSCF0002.JPG" 544 408]
member :: Frame -> String
member frame = "::/DCIM/100_FUJI/" ++ filename frame
makeFrame :: FilePath -> FilePath -> Frame -> IO ()
makeFrame ffmpeg root frame = do
  let path = root </> filename frame
      scene = "testsrc2=size=" ++ show (width frame) ++ "x" ++ show (height frame) ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  bytes <- B.length <$> B.readFile path
  putStrLn (filename frame ++ ": " ++ show (width frame, height frame) ++ ", " ++ show bytes ++ " bytes")

diskBytes :: Int
diskBytes = 640 * 8 * 32 * 512
le :: Int -> B.ByteString -> Int -> Int
le n bytes at = sum [fromIntegral (B.index bytes (at + i)) * 256 ^ i | i <- [0..n-1]]
data Extent = Extent { base :: Int, lengthSectors :: Int } deriving (Eq, Show)
end :: Extent -> Int
end extent = (base extent + lengthSectors extent) * 512
selected :: Extent -> B.ByteString -> B.ByteString
selected extent = B.take (lengthSectors extent * 512) . B.drop (base extent * 512)

primary :: B.ByteString -> IO Extent
primary image = do
  check "formatter emitted a signed MBR with only the first FAT16 data entry"
    (B.length image == diskBytes && B.take 2 (B.drop 510 image) == B.pack [0x55,0xaa] &&
     B.index image 450 == 6 && B.index image 446 `elem` [0,0x80] && B.all (== 0) (B.take 48 (B.drop 462 image)))
  let extent = Extent (le 4 image 454) (le 4 image 458)
  check "actual MBR data extent is nonzero and within the bounded image"
    (base extent > 0 && lengthSectors extent > 0 && end extent <= B.length image)
  pure extent

data Geometry = Geometry { start :: Int, sectors :: Int, fatStart :: Int, fatLength :: Int,
                           dataStart :: Int, rootLocation :: Int, spc :: Int, clusters :: Int,
                           reserved :: Int, rootEntries :: Int, sectorBytes :: Int } deriving (Eq, Show)
geometryLine :: Geometry -> String
geometryLine g = unwords (["geometry", "Fat16"] ++ map show [start g, sectors g, fatStart g, fatLength g,
  dataStart g, rootLocation g, spc g, clusters g, reserved g, rootEntries g, sectorBytes g])
fatGeometry :: Extent -> B.ByteString -> IO Geometry
fatGeometry extent bytes = do
  let w = le 2 bytes
      d = le 4 bytes
      sector = w 11
      cluster = fromIntegral (B.index bytes 13)
      res = w 14
      len = w 22
      entries = w 17
      fat = base extent + res
      root = fat + 2 * len
      dataSector = root + (entries * 32 + 511) `div` 512
      total = if w 19 == 0 then d 32 else w 19
  check "independent BPB describes two FATs and the actual data extent"
    (sector == 512 && cluster > 0 && res > 0 && len > 0 && entries > 0 && B.index bytes 16 == 2 &&
     d 28 == base extent && total == lengthSectors extent && B.take 2 (B.drop 510 bytes) == B.pack [0x55,0xaa] &&
     dataSector < base extent + total)
  let count = (total - (dataSector - base extent)) `div` cluster
  check "independent cluster classification and FAT capacity are FAT16"
    (count >= 4085 && count < 65525 && len * 256 >= count + 2)
  pure (Geometry (base extent) total fat len dataSector root cluster count res entries sector)

fatFree :: Geometry -> B.ByteString -> IO (Int, Int)
fatFree g bytes = do
  let first = B.take (fatLength g * 512) (B.drop ((fatStart g - start g) * 512) bytes)
      mirror = B.take (fatLength g * 512) (B.drop ((fatStart g - start g + fatLength g) * 512) bytes)
      free = [n | n <- [2 .. clusters g + 1], le 2 first (n * 2) == 0]
  check "independent FAT mirrors agree" (first == mirror)
  pure (length free, case free of n:_ -> n; [] -> 0)
publicationLine :: Geometry -> (Int, Int) -> Int -> String
publicationLine g (free,next) state = unwords ("publication" : map show [free, next, spc g * 512, free * spc g * 512, state])

mtoolsImage :: Extent -> FilePath -> String
mtoolsImage extent path = path ++ "@@" ++ show (base extent * 512)
freeBytes :: FilePath -> String -> IO Int
freeBytes mdir image = do
  output <- runTool mdir ["-i", image, "::/"]
  case [filter isDigit row | row <- lines output, "bytes free" `isSuffixOf` dropWhileEnd isSpace row] of
    [digits] | not (null digits) -> pure (read digits)
    _ -> ioError (userError ("missing mdir free allocation count: " ++ output))
checkListing :: FilePath -> String -> String -> [FilePath] -> IO ()
checkListing mdir image directory names = do
  output <- runTool mdir ["-i", image, "-b", directory]
  check "independent mtools lists exact directory members" (sort (map takeFileName (lines output)) == sort names)
extract :: FilePath -> String -> FilePath -> FilePath -> String -> IO ()
extract mcopy image expected destination name = do
  _ <- runTool mcopy ["-i", image, name, destination]
  check ("mtools independently extracts exact bytes: " ++ name) =<<
    ((==) <$> B.readFile expected <*> B.readFile destination)
absent :: FilePath -> String -> FilePath -> String -> IO ()
absent mcopy image destination name = do
  (code, _, _) <- readCreateProcessWithExitCode (proc mcopy ["-i", image, name, destination]) ""
  check ("independent mcopy cannot extract obsolete entry: " ++ name) (code /= ExitSuccess)

checkFsck :: FilePath -> FilePath -> Geometry -> (Int, Int) -> Int -> B.ByteString -> IO ()
checkFsck fsck path g (free,_) files bytes = do
  B.writeFile path bytes
  (code, out, err) <- readCreateProcessWithExitCode (proc fsck ["-n", "-v", path]) ""
  putStr out
  putStr err
  putStrLn ("read-only fsck.fat exit: " ++ show code)
  check "read-only checker left exact partition extent unchanged" . (== bytes) =<< B.readFile path
  -- Capacity FAT16's generated extended BPB has an all-zero label. This is
  -- an observed incompatibility, not a clean fsck verdict or a repair.
  check "generated label is still the formatter's zero-filled extended BPB field"
    (B.index bytes 38 == 0x29 && B.all (== 0) (B.take 11 (B.drop 43 bytes)) && B.index bytes 21 == 0xf8)
  let atSector label offset = label ++ show (offset * 512) ++ " (sector " ++ show offset ++ ")"
      observed = map (unwords . words) (filter (not . all isSpace) (lines out))
      expected =
        [ "fsck.fat 4.2 (2021-01-31)"
        , "Checking we can access the last sector of the filesystem"
        , "Boot sector contents:"
        , "System ID \"" ++ BC.unpack (B.take 8 (B.drop 3 bytes)) ++ "\""
        , "Media byte 0xf8 (hard disk)"
        , show (sectorBytes g) ++ " bytes per logical sector"
        , show (spc g * 512) ++ " bytes per cluster"
        , show (reserved g) ++ " reserved sector"
        , atSector "First FAT starts at byte " (fatStart g - start g)
        , "2 FATs, 16 bit entries"
        , show (fatLength g * 512) ++ " bytes per FAT (= " ++ show (fatLength g) ++ " sectors)"
        , atSector "Root directory starts at byte " (rootLocation g - start g)
        , show (rootEntries g) ++ " root directory entries"
        , atSector "Data area starts at byte " (dataStart g - start g)
        , show (clusters g) ++ " data clusters (" ++ show (clusters g * spc g * 512) ++ " bytes)"
        , show (le 2 bytes 24) ++ " sectors/track, " ++ show (le 2 bytes 26) ++ " heads"
        , show (start g) ++ " hidden sectors"
        , show (sectors g) ++ " sectors total"
        , "Label '' stored in boot sector is not valid."
        , "Auto-removing label from boot sector."
        , "Checking for unused clusters."
        , "Leaving filesystem unchanged."
        , path ++ ": " ++ show files ++ " files, " ++ show (clusters g - free) ++ "/" ++ show (clusters g) ++ " clusters"
        ]
  check "fsck reports only the known non-clean label diagnostic and exact independent geometry/usage"
    (code == ExitFailure 1 && null err && observed == expected)
  putStrLn "NON-CLEAN independent fsck.fat verdict: invalid empty boot label only; no repair performed"

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, fsck, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    forM_ (oldFrame : frames) (makeFrame ffmpeg root)
    let original = root </> "original.img"
        cancelled = root </> "cancelled.img"
        protected = root </> "write-protected.img"
        formatted = root </> "formatted.img"
        saved = root </> "saved.img"
        frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
        invoke op input output chosen = do
          observed <- runTool probe ([op,input,output] ++ concatMap frameArgs chosen)
          putStr observed
          pure (lines observed)
        sentinel = B.replicate 512 0xa5
    _ <- runTool mformat ["-i", original, "-C", "-t", "640", "-h", "8", "-n", "32", "-c", "32", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    _ <- runTool mcopy ["-i", original, root </> filename oldFrame, member oldFrame]
    B.writeFile (root </> "OLD.TXT") (B.pack [111,108,100,32,109,97,114,107,101,114,10])
    _ <- runTool mcopy ["-i", original, root </> "OLD.TXT", "::/OLD.TXT"]
    withBinaryFile original ReadWriteMode $ \handle -> do
      hSeek handle AbsoluteSeek (toInteger (diskBytes - 512))
      B.hPut handle sentinel
    before <- B.readFile original
    check "independent input has exactly the requested bounded capacity" (B.length before == diskBytes)
    oldGeometry <- fatGeometry (Extent 0 (diskBytes `div` 512)) before
    oldFree <- fatFree oldGeometry before
    checkListing mdir original "::/DCIM/100_FUJI" [filename oldFrame]
    extract mcopy original (root </> filename oldFrame) (root </> "old-photo.jpg") (member oldFrame)
    extract mcopy original (root </> "OLD.TXT") (root </> "old-marker.txt") "::/OLD.TXT"

    forM_ [("cancelled",cancelled,0),("write-protected",protected,16)] $ \(op,path,state) -> do
      observed <- invoke op original path []
      check "refused format preserves the prior free publication" (publicationLine oldGeometry oldFree state `elem` observed)
      check (op ++ ": exact input image unchanged") . (== before) =<< B.readFile path
    formattedOutput <- invoke "format" original formatted []
    formattedBytes <- B.readFile formatted
    extent <- primary formattedBytes
    let formattedVolume = selected extent formattedBytes
        formattedImage = mtoolsImage extent formatted
    g <- fatGeometry extent formattedVolume
    freeBefore <- fatFree g formattedVolume
    check "fresh production mount/formatter agrees with independent MBR/BPB" (geometryLine g `elem` formattedOutput)
    check "formatter published the independently counted complete free FAT" (freeBefore == (clusters g,2) && publicationLine g freeBefore 0 `elem` formattedOutput)
    check "quick format leaves ordinary data-area tail marker" (B.drop (diskBytes - 512) formattedBytes == sentinel)
    checkListing mdir formattedImage "::/" []
    absent mcopy formattedImage (root </> "obsolete-photo.jpg") (member oldFrame)
    absent mcopy formattedImage (root </> "obsolete-marker.txt") "::/OLD.TXT"
    externalBefore <- freeBytes mdir formattedImage
    check "mtools agrees on the format's complete published free bytes" (externalBefore == fst freeBefore * spc g * 512)
    putStrLn ("owned format geometry: " ++ show g ++ ", free clusters " ++ show (fst freeBefore))

    savedOutput <- invoke "save" formatted saved frames
    savedBytes <- B.readFile saved
    savedExtent <- primary savedBytes
    check "numbered save preserves exact selected MBR extent" (savedExtent == extent)
    let savedVolume = selected extent savedBytes
        savedImage = mtoolsImage extent saved
    gAfter <- fatGeometry extent savedVolume
    check "fresh mounted geometry and boot unchanged across save"
      (gAfter == g && geometryLine gAfter `elem` savedOutput && B.take 512 savedVolume == B.take 512 formattedVolume &&
       B.take (base extent * 512) savedBytes == B.take (base extent * 512) formattedBytes)
    freeAfter <- fatFree gAfter savedVolume
    sizes <- mapM (fmap B.length . B.readFile . (root </>) . filename) frames
    let cb = spc g * 512
        used = 2 + sum [(n + cb - 1) `div` cb | n <- sizes]
    check "FAT allocation delta and refreshed runtime publication reflect only directories and JPEGs"
      (fst freeBefore - fst freeAfter == used && publicationLine gAfter freeAfter 0 `elem` savedOutput)
    checkListing mdir savedImage "::/DCIM/100_FUJI" (map filename frames)
    forM_ frames $ \frame -> extract mcopy savedImage (root </> filename frame) (root </> ("saved-" ++ filename frame)) (member frame)
    externalAfter <- freeBytes mdir savedImage
    check "mtools agrees on exact allocation delta after numbered save" (externalBefore - externalAfter == used * cb)
    reopened <- invoke "verify" saved "-" frames
    check "fresh reopened primary uses independent geometry" (geometryLine gAfter `elem` reopened)
    check "source, formatted input and reopened output all remain unchanged" =<< do
      source <- B.readFile original
      formatInput <- B.readFile formatted
      reopenedBytes <- B.readFile saved
      pure (source == before && formatInput == formattedBytes && reopenedBytes == savedBytes)
    check "save does not clear the nonzero unallocated data tail" (B.drop (diskBytes - 512) savedBytes == sentinel)
    putStrLn ("mtools verifies exact saved JPEG bytes; free clusters " ++ show (fst freeBefore) ++ " -> " ++ show (fst freeAfter) ++ ", two directories, data tail preserved")
    checkFsck fsck (root </> "formatted-partition.img") g freeBefore 0 formattedVolume
    checkFsck fsck (root </> "saved-partition.img") gAfter freeAfter (2 + length frames) savedVolume
