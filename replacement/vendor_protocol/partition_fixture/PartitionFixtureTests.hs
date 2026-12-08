module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import Data.Char (isSpace)
import Data.List (isPrefixOf, sort)
import System.Directory (createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
import System.IO (IOMode (..), hClose, hSetFileSize, openTempFile, withBinaryFile)
import System.Process (StdStream (..), createProcess, proc, readCreateProcessWithExitCode, std_out, waitForProcess)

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
        (root, handle) <- openTempFile temporary "independent-primary-data"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Frame = Frame { filename :: FilePath, width :: Int, height :: Int }
seedFrame :: Frame
seedFrame = Frame "DSCF0001.JPG" 320 240
frames :: [Frame]
frames = [seedFrame, Frame "DSCF0002.JPG" 416 304, Frame "DSCF0003.JPG" 448 336]
member :: Frame -> String
member frame = "DCIM/100_FUJI/" ++ filename frame
makeFrame :: FilePath -> FilePath -> Frame -> IO ()
makeFrame ffmpeg root frame = do
  let path = root </> filename frame
      scene = "testsrc2=size=" ++ show (width frame) ++ "x" ++ show (height frame) ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  pure ()

le :: Int -> B.ByteString -> Int -> Int
le bytes image offset = sum [fromIntegral (B.index image (offset + n)) * 256 ^ n | n <- [0 .. bytes - 1]]
le32 :: Int -> B.ByteString
le32 n = B.pack [fromIntegral (n `div` 256 ^ i) | i <- [0 :: Int .. 3]]
data Extent = Extent { base :: Int, extentSectors :: Int } deriving (Eq, Show)
end :: Extent -> Int
end e = (base e + extentSectors e) * 512
selected :: Extent -> B.ByteString -> B.ByteString
selected e = B.take (extentSectors e * 512) . B.drop (base e * 512)

-- Standard primary MBR entries, with saturated legacy CHS fields and explicit
-- little-endian LBA start/count. The first and fourth entries are opaque
-- neighboring data sentinels; the selected third entry holds only the formatter
-- bytes. The MBR has no boot code and no GPT or extended table.
compose :: Int -> Extent -> B.ByteString -> IO B.ByteString
compose kind e partition = do
  check "source partition extent is exact" (base e > 32 && B.length partition == extentSectors e * 512)
  let entry :: Int -> Int -> Int -> B.ByteString
      entry typ lba count = B.pack [0, 0xfe, 0xff, 0xff, fromIntegral typ, 0xfe, 0xff, 0xff] <> le32 lba <> le32 count
      mbr = B.replicate 446 0 <> entry 0x83 1 31 <> B.replicate 16 0 <>
            entry kind (base e) (extentSectors e) <> entry 0x83 (base e + extentSectors e + 1) 8 <> B.pack [0x55, 0xaa]
      disk = mbr <> B.replicate ((base e - 1) * 512) 0x5a <> partition <> B.replicate (16 * 512) 0xa5
  check "entire independently formatted partition unchanged when composing MBR" (selected e disk == partition)
  pure disk

outside :: Extent -> B.ByteString -> B.ByteString -> IO ()
outside e before after = check "MBR, prepartition gap, both opaque neighbors and trailing sectors unchanged"
  (B.length before == B.length after && B.take (base e * 512) before == B.take (base e * 512) after &&
   B.drop (end e) before == B.drop (end e) after)

data Geometry = Geometry { fsKind :: String, start :: Int, lengthSectors :: Int, fatStart :: Int, fatLength :: Int,
                           dataStart :: Int, rootLocation :: Int, spc :: Int, clusters :: Int } deriving (Eq, Show)
geometryLine :: Geometry -> String
geometryLine g = unwords (["geometry", fsKind g] ++ map show [start g, lengthSectors g, fatStart g, fatLength g, dataStart g, rootLocation g, spc g, clusters g])

fatGeometry :: Bool -> Extent -> B.ByteString -> IO Geometry
fatGeometry fat32 e bytes = do
  let w = le 2 bytes
      d = le 4 bytes
      fat = base e + w 14
      lengthFat = if fat32 then d 36 else w 22
      rootSector = fat + 2 * lengthFat
      dataSector = rootSector + (w 17 * 32 + 511) `div` 512
      sectors = if w 19 == 0 then d 32 else w 19
      clusterSectors = fromIntegral (B.index bytes 13)
      clusterCount = (sectors - (dataSector - base e)) `div` clusterSectors
      root = if fat32 then d 44 else rootSector
  check "independent FAT BPB describes the MBR's nonzero offset and bounded data volume"
    (w 11 == 512 && d 28 == base e && sectors <= extentSectors e && B.index bytes 16 == 2 &&
     if fat32 then w 17 == 0 && w 22 == 0 && clusterCount >= 65525 else w 17 > 0 && clusterCount >= 4085 && clusterCount < 65525)
  pure (Geometry (if fat32 then "Fat32" else "Fat16") (base e) sectors fat lengthFat dataSector root clusterSectors clusterCount)

fatFree :: Geometry -> B.ByteString -> IO Int
fatFree g bytes = do
  let first = B.take (fatLength g * 512) (B.drop ((fatStart g - start g) * 512) bytes)
      mirror = B.take (fatLength g * 512) (B.drop ((fatStart g - start g + fatLength g) * 512) bytes)
      fat32 = fsKind g == "Fat32"
      widthBytes = if fat32 then 4 else 2
      mask = if fat32 then 0x0fffffff else 0xffff
      free = length [n | n <- [2 .. clusters g + 1], le widthBytes first (n * widthBytes) .&. mask == 0]
  check "independent FAT mirror comparison" (first == mirror)
  if fat32 then do
    let fsInfoOffset = le 2 bytes 48 * 512
        count = le 4 bytes (fsInfoOffset + 488)
    check "known primary FSInfo free count matches actual FAT32 FAT entries" (count == free)
  else pure ()
  pure free

exfatGeometry :: Extent -> B.ByteString -> IO Geometry
exfatGeometry e bytes = do
  let d = le 4 bytes
      q = le 8 bytes
      sectors = q 72
      clusterSectors = 2 ^ (fromIntegral (B.index bytes 109) :: Int)
  check "independent exFAT VBR retains its actual formatter offset and extent"
    (B.take 8 (B.drop 3 bytes) == B.pack [69,88,70,65,84,32,32,32] && q 64 == base e && sectors <= extentSectors e && B.index bytes 108 == 9)
  pure (Geometry "ExFat" (base e) sectors (base e + d 80) (d 84) (base e + d 88) (d 96) clusterSectors (d 92))

formatFat :: FilePath -> FilePath -> Bool -> IO (Extent, B.ByteString)
formatFat mformat path fat32 = do
  let partitionStart = 2048
      args = if fat32 then ["-F", "-t", "512", "-h", "8", "-n", "32", "-c", "1"] else
                          ["-t", "256", "-h", "4", "-n", "32", "-c", "1"]
  _ <- runTool mformat (["-i", path, "-C", "-H", show partitionStart] ++ args ++ ["::"])
  bytes <- B.readFile path
  check "mtools wrote a whole-sector independent data volume with explicit hidden sectors"
    (B.length bytes `mod` 512 == 0 && le 4 bytes 28 == partitionStart)
  pure (Extent partitionStart (B.length bytes `div` 512), bytes)

-- exfatprogs 1.4.3 mkfs.exfat(8) -P mbr is recursive at LBA 0, while
-- -P gpt formats a real nonzero-offset partition. Use the latter's data extent
-- verbatim and replace only its surrounding partition table in compose.
formatExfat :: FilePath -> FilePath -> IO (Extent, B.ByteString)
formatExfat mkfs path = do
  withBinaryFile path WriteMode (`hSetFileSize` (32 * 1024 * 1024))
  _ <- runTool mkfs ["-P", "gpt", "-K", "-s", "512", "-c", "1K", "-L", "FIXTURE", path]
  disk <- B.readFile path
  let gpt = B.take 512 (B.drop 512 disk)
      entrySector = le 8 gpt 72
      entryBytes = le 4 gpt 84
      entry = B.take entryBytes (B.drop (entrySector * 512) disk)
      first = le 8 entry 32
      lastLba = le 8 entry 40
      e = Extent first (lastLba - first + 1)
  check "independent formatter created a real GPT source data extent"
    (B.take 8 gpt == B.pack [69,70,73,32,80,65,82,84] && entryBytes >= 128 && first > 32 && lastLba >= first && end e <= B.length disk)
  let bytes = selected e disk
  _ <- exfatGeometry e bytes
  putStrLn ("exfatprogs source extent: " ++ show e)
  pure (e, bytes)

mtoolsImage :: Extent -> FilePath -> String
mtoolsImage e path = path ++ "@@" ++ show (base e * 512)

checkFatFiles :: FilePath -> FilePath -> FilePath -> FilePath -> Extent -> String -> [Frame] -> IO ()
checkFatFiles mdir mcopy root card e phase selectedFrames = do
  let image = mtoolsImage e card
  listing <- runTool mdir ["-i", image, "-b", "::/DCIM/100_FUJI"]
  check "mtools lists selected partition's exact JPEG names" (sort (map takeFileName (lines listing)) == sort (map filename selectedFrames))
  forM_ selectedFrames $ \frame -> do
    let destination = root </> (phase ++ "-" ++ filename frame)
    _ <- runTool mcopy ["-i", image, "::/" ++ member frame, destination]
    expected <- B.readFile (root </> filename frame)
    extracted <- B.readFile destination
    check ("mtools extraction at nonzero offset: " ++ member frame) (extracted == expected)

freeExfat :: FilePath -> FilePath -> IO Int
freeExfat dump path = do
  output <- runTool dump [path]
  case [dropWhile isSpace (drop 14 row) | line <- lines output, let row = dropWhile isSpace line, "Free Clusters:" `isPrefixOf` row] of
    [value] -> pure (read value)
    _ -> ioError (userError ("missing dump.exfat free count: " ++ output))

cleanExfat :: FilePath -> FilePath -> Int -> Int -> IO ()
cleanExfat fsck path dirs files = do
  output <- runTool fsck ["-n", "-v", path]
  check "independent fsck of selected extent reports clean files and directories"
    (any (isPrefixOf (path ++ ": clean. directories " ++ show dirs ++ ", files " ++ show files)) (lines output))

checkExfatFiles :: FilePath -> FilePath -> FilePath -> FilePath -> Extent -> IO ()
checkExfatFiles fls icat root card e = do
  let offset = ["-f", "exfat", "-o", show (base e)]
  listing <- runTool fls (offset ++ ["-r", "-p", "-u", card])
  let entries = [(takeWhile (/= ':') (last (words prefix)), dropWhile isSpace (drop 1 suffix)) |
                  line <- lines listing, let (prefix, suffix) = break (== ':') line,
                  not (null suffix), "DCIM/100_FUJI/" `isPrefixOf` dropWhile isSpace (drop 1 suffix)]
  check "sleuthkit lists exact exFAT JPEG names at MBR offset" (sort (map snd entries) == sort (map member frames))
  forM_ frames $ \frame -> do
    inode <- case [i | (i, name) <- entries, name == member frame] of
      [value] -> pure value
      _ -> ioError (userError "missing or duplicate exFAT member")
    let destination = root </> ("exfat-" ++ filename frame)
    withBinaryFile destination WriteMode $ \handle -> do
      (_, _, _, process) <- createProcess (proc icat (offset ++ [card, inode])) {std_out = UseHandle handle}
      code <- waitForProcess process
      check "independent icat extraction" (code == ExitSuccess)
    expected <- B.readFile (root </> filename frame)
    extracted <- B.readFile destination
    check ("icat exact bytes at partition offset: " ++ member frame) (extracted == expected)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, mkfs, fsck, dump, fls, icat, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    forM_ frames (makeFrame ffmpeg root)
    let frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
        invoke op input output g = do
          observed <- runTool probe ([op, input, "3", output] ++ concatMap frameArgs frames)
          check "mounted absolute geometry agrees with independent BPB parser" (geometryLine g `elem` lines observed)
        allocated g chosen = do
          sizes <- mapM (fmap B.length . B.readFile . (root </>) . filename) chosen
          let cb = spc g * 512
          pure (sum [(size + cb - 1) `div` cb | size <- sizes])
    forM_ [False, True] $ \fat32 -> do
      let label = if fat32 then "fat32" else "fat16"
          original = root </> (label ++ "-original.img")
          saved = root </> (label ++ "-saved.img")
      (e, source) <- formatFat mformat (root </> (label ++ "-source.img")) fat32
      putStrLn (label ++ " mtools source extent: " ++ show e)
      composed <- compose (if fat32 then 0x0c else 0x0e) e source
      B.writeFile original composed
      let image = mtoolsImage e original
      _ <- runTool mmd ["-i", image, "::/DCIM"]
      _ <- runTool mmd ["-i", image, "::/DCIM/100_FUJI"]
      _ <- runTool mcopy ["-i", image, root </> filename seedFrame, "::/" ++ member seedFrame]
      before <- B.readFile original
      outside e composed before
      let beforeVolume = selected e before
      check "mtools-populated primary retains exact formatter boot sector" (B.take 512 beforeVolume == B.take 512 source)
      g <- fatGeometry fat32 e beforeVolume
      freeBefore <- fatFree g beforeVolume
      checkFatFiles mdir mcopy root original e (label ++ "-input") (take 1 frames)
      invoke "save" original saved g
      after <- B.readFile saved
      outside e before after
      let afterVolume = selected e after
      check "selected primary boot sector unchanged by save" (B.take 512 beforeVolume == B.take 512 afterVolume)
      gAfter <- fatGeometry fat32 e afterVolume
      check "saved FAT geometry unchanged" (gAfter == g)
      freeAfter <- fatFree gAfter afterVolume
      count <- allocated g (drop 1 frames)
      check "FAT allocation delta equals new JPEG data clusters" (freeBefore - freeAfter == count)
      putStrLn (label ++ ": " ++ show g ++ ", free " ++ show freeBefore ++ " -> " ++ show freeAfter)
      invoke "verify" saved "-" g
      checkFatFiles mdir mcopy root saved e (label ++ "-saved") frames
      check "source disk unchanged" . (== before) =<< B.readFile original
      check "browsing/external extraction left saved disk unchanged" . (== after) =<< B.readFile saved
    let original = root </> "exfat-original.img"
        saved = root </> "exfat-saved.img"
        beforeSlice = root </> "exfat-before-volume.img"
        afterSlice = root </> "exfat-after-volume.img"
    (e, source) <- formatExfat mkfs (root </> "exfat-formatter-gpt.img")
    before <- compose 0x07 e source
    B.writeFile original before
    B.writeFile beforeSlice (selected e before)
    cleanExfat fsck beforeSlice 1 0
    freeBefore <- freeExfat dump beforeSlice
    g <- exfatGeometry e (selected e before)
    check "composed exFAT primary keeps exact formatter boot regions" (B.take (24 * 512) (selected e before) == B.take (24 * 512) source)
    invoke "save" original saved g
    after <- B.readFile saved
    outside e before after
    let afterVolume = selected e after
    check "save preserves both original exFAT boot regions" (B.take (24 * 512) afterVolume == B.take (24 * 512) source)
    gAfter <- exfatGeometry e afterVolume
    check "saved exFAT geometry unchanged" (gAfter == g)
    B.writeFile afterSlice afterVolume
    cleanExfat fsck afterSlice 3 3
    freeAfter <- freeExfat dump afterSlice
    count <- allocated g frames
    check "exFAT bitmap free count reflects two directories and JPEG data" (freeBefore - freeAfter == 2 + count)
    putStrLn ("exFAT: " ++ show g ++ ", free " ++ show freeBefore ++ " -> " ++ show freeAfter)
    invoke "verify" saved "-" g
    checkExfatFiles fls icat root saved e
    check "source disk unchanged" . (== before) =<< B.readFile original
    check "browsing/external extraction left saved disk unchanged" . (== after) =<< B.readFile saved
