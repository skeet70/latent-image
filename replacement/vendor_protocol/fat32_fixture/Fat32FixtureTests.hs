module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import Data.List (nub, sort)
import System.Directory (createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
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
        (root, handle) <- openTempFile temporary "independent-fat32"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Frame = Frame { folder :: String, filename :: FilePath, width :: Int, height :: Int }
frames :: [Frame]
frames = [Frame "100_FUJI" "DSCF0998.JPG" 320 240, Frame "100_FUJI" "DSCF0999.JPG" 352 256,
          Frame "101_FUJI" "DSCF1001.JPG" 416 304, Frame "101_FUJI" "DSCF1002.JPG" 448 336]
member :: Frame -> String
member frame = "::/DCIM/" ++ folder frame ++ "/" ++ filename frame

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

data Volume = Volume { total :: Int, fatStart :: Int, fatLength :: Int, heap :: Int, rootCluster :: Int,
                       spc :: Int, clusters :: Int, fsInfo :: Int } deriving (Eq, Show)

inspect :: B.ByteString -> IO (Volume, Int)
inspect image = do
  let w = le 2 image
      d = le 4 image
      start = w 14
      fat = d 36
      dataStart = start + 2 * fat
      sectors = d 32
      clusterSectors = fromIntegral (B.index image 13)
      clusterCount = (sectors - dataStart) `div` clusterSectors
      root = d 44
      infoSector = w 48
      volume = Volume sectors start fat dataStart root clusterSectors clusterCount infoSector
  check "mformat produced ordinary FAT32 with BPB geometry, not the formatter's layout"
    (w 11 == 512 && B.index image 16 == 2 && w 17 == 0 && w 19 == 0 && w 22 == 0 && w 40 == 0 &&
     d 28 == 0 && sectors * 512 == B.length image && clusterCount >= 65525 && root >= 2 && root <= clusterCount + 1 &&
     fat * 128 >= clusterCount + 2 && infoSector > 0 && infoSector < start)
  let first = B.take (fat * 512) (B.drop (start * 512) image)
      mirror = B.take (fat * 512) (B.drop ((start + fat) * 512) image)
      actualFree = length [n | n <- [2 .. clusterCount + 1], le 4 first (n * 4) .&. 0x0fffffff == 0]
      info = B.take 512 (B.drop (infoSector * 512) image)
      free = le 4 info 488
      next = le 4 info 492
  check "independent FAT copies are byte-identical" (first == mirror)
  check "primary FSInfo signatures and known or unknown hint bounds"
    (le 4 info 0 == 0x41615252 && le 4 info 484 == 0x61417272 && le 4 info 508 == 0xaa550000 &&
     (next == 0xffffffff || next >= 2 && next <= clusterCount + 1))
  check "known primary FSInfo count matches independent FAT entry count" (free == 0xffffffff || free == actualFree)
  putStrLn (show volume ++ ": FAT free=" ++ show actualFree ++ ", FSInfo free=" ++ show free ++ ", hint=" ++ show next)
  pure (volume, actualFree)

geometry :: Volume -> String
geometry v = unwords ("geometry" : map show [total v, fatStart v, fatLength v, heap v, rootCluster v, spc v, clusters v])

verifyFiles :: FilePath -> FilePath -> FilePath -> FilePath -> String -> [Frame] -> IO ()
verifyFiles mdir mcopy root card phase selected = do
  forM_ (nub (map folder selected)) $ \name -> do
    listing <- runTool mdir ["-i", card, "-b", "::/DCIM/" ++ name]
    check ("independent exact JPEG listing for " ++ name)
      (sort (map takeFileName (lines listing)) == sort [filename f | f <- selected, folder f == name])
  forM_ selected $ \frame -> do
    let destination = root </> (phase ++ "-" ++ filename frame)
    _ <- runTool mcopy ["-i", card, member frame, destination]
    expected <- B.readFile (root </> filename frame)
    actual <- B.readFile destination
    check ("independently extracted complete bytes for " ++ member frame) (actual == expected)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        saved = root </> "saved.img"
        frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
        invoke operation input output = runTool probe ([operation, input, output] ++ concatMap frameArgs frames)
    forM_ frames (makeFrame ffmpeg root)
    _ <- runTool mformat ["-i", original, "-C", "-F", "-t", "512", "-h", "8", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    forM_ (take 2 frames) $ \frame -> do
      _ <- runTool mcopy ["-i", original, root </> filename frame, member frame]
      pure ()
    verifyFiles mdir mcopy root original "input" (take 2 frames)
    before <- B.readFile original
    (layout, freeBefore) <- inspect before
    check "fixture uses exactly 64 MiB and 512-byte clusters" (B.length before == 64 * 1024 * 1024 && spc layout == 1)
    let countOffset = fsInfo layout * 512 + 488
    check "fixture has known FSInfo count before write" (le 4 before countOffset == freeBefore)
    result <- invoke "save" original saved
    check "production mounted geometry agrees with independent BPB parser" (geometry layout `elem` lines result)
    after <- B.readFile saved
    (savedLayout, freeAfter) <- inspect after
    check "save preserves geometry" (layout == savedLayout)
    sizes <- mapM (fmap B.length . B.readFile . (root </>) . filename) (drop 2 frames)
    let clusterBytes = spc layout * 512
        allocated = 1 + sum [(size + clusterBytes - 1) `div` clusterBytes | size <- sizes]
    check "FAT free count reflects new rollover directory and JPEG data" (freeBefore - freeAfter == allocated)
    check "known primary FSInfo count was updated, not invalidated" (le 4 after countOffset == freeAfter)
    let reservedEnd = fatStart layout * 512
    check "reserved sectors including backup boot and FSInfo unchanged except live primary hints"
      (B.take countOffset before == B.take countOffset after &&
       B.take (reservedEnd - countOffset - 8) (B.drop (countOffset + 8) before) ==
       B.take (reservedEnd - countOffset - 8) (B.drop (countOffset + 8) after))
    verifyFiles mdir mcopy root saved "saved" frames
    reopened <- invoke "verify" saved "-"
    check "production remount of completed save agrees with original geometry" (geometry layout `elem` lines reopened)
    check "source image unchanged" . (== before) =<< B.readFile original
    check "browsing did not modify saved image" . (== after) =<< B.readFile saved
