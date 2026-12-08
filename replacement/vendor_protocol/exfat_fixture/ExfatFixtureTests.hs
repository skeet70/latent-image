module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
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
runTool tool arguments = do
  (code, out, err) <- readCreateProcessWithExitCode (proc tool arguments) ""
  check (takeFileName tool ++ " " ++ unwords arguments ++ ": " ++ err ++ out) (code == ExitSuccess)
  pure out

withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "independent-exfat"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Frame = Frame { filename :: FilePath, width :: Int, height :: Int }

frames :: [Frame]
frames = [Frame "DSCF0001.JPG" 320 240, Frame "DSCF0002.JPG" 416 304, Frame "DSCF0003.JPG" 448 336]

member :: Frame -> String
member frame = "DCIM/100_FUJI/" ++ filename frame

makeFrame :: FilePath -> FilePath -> Frame -> IO ()
makeFrame ffmpeg root frame = do
  let path = root </> filename frame
      scene = "testsrc2=size=" ++ show (width frame) ++ "x" ++ show (height frame) ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  bytes <- B.readFile path
  putStrLn (filename frame ++ ": " ++ show (width frame, height frame) ++ ", " ++ show (B.length bytes) ++ " encoded bytes")

fields :: String -> String -> [String]
fields label output = [dropWhile isSpace (drop (length label) row) | line <- lines output,
                         let row = dropWhile isSpace line, label `isPrefixOf` row]

field :: String -> String -> String
field label output = case fields label output of
  [value] -> value
  _ -> error ("missing or repeated dump.exfat field: " ++ label ++ "\n" ++ output)

clean :: FilePath -> FilePath -> Int -> Int -> IO ()
clean fsck card dirs files = do
  output <- runTool fsck ["-n", "-v", card]
  putStr output
  check "read-only fsck reports a clean volume and expected directory/file count"
    (any (isPrefixOf (card ++ ": clean. directories " ++ show dirs ++ ", files " ++ show files)) (lines output))

extract :: FilePath -> FilePath -> FilePath -> String -> B.ByteString -> IO ()
extract icat card destination inode expected = do
  withBinaryFile destination WriteMode $ \handle -> do
    (_, _, _, process) <- createProcess (proc icat ["-f", "exfat", card, inode]) {std_out = UseHandle handle}
    code <- waitForProcess process
    check ("icat extraction of " ++ inode) (code == ExitSuccess)
  actual <- B.readFile destination
  check ("independent complete byte extraction: " ++ destination) (actual == expected)

verify :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> String -> Bool -> IO ()
verify dump fls icat istat root card phase protected = do
  listing <- runTool fls ["-f", "exfat", "-r", "-p", "-u", card]
  putStr listing
  let members = [(takeWhile (/= ':') (last (words prefix)), dropWhile isSpace (drop 1 suffix)) |
                  line <- lines listing, let (prefix, suffix) = break (== ':') line,
                  not (null suffix), "DCIM/100_FUJI/" `isPrefixOf` dropWhile isSpace (drop 1 suffix)]
  check "independent fls reports exactly the three JPEG names" (sort (map snd members) == sort (map member frames))
  forM_ (zip [0 :: Int ..] frames) $ \(index, frame) -> do
    expected <- B.readFile (root </> filename frame)
    inode <- case [i | (i, name) <- members, name == member frame] of
      [value] -> pure value
      _ -> ioError (userError ("missing or duplicate fls member: " ++ member frame))
    extract icat card (root </> (phase ++ "-" ++ filename frame)) inode expected
    entries <- runTool dump ["-d", '/' : member frame, "-c", card]
    putStr entries
    check ("dump reports allocated size exactly for " ++ filename frame)
      (field "DataLength:" entries == show (B.length expected) && field "ValidDataLength:" entries == show (B.length expected))
    check ("dump reports expected file attributes for " ++ filename frame)
      (field "FileAttributes:" entries == if index == 1 && protected then "0x0021" else "0x0020")
    -- dump.exfat 1.4.3 prints zero for these dates even when the on-media
    -- fields are nonzero; the independently implemented istat decodes them.
    metadata <- runTool istat ["-f", "exfat", "-z", "UTC", card, inode]
    putStr metadata
    check ("istat reports valid clock-less exFAT dates for " ++ filename frame)
      (all (\label -> "1980-01-01 00:00:00" `isPrefixOf` field label metadata)
        ["Created:", "Written:", "Accessed:"])
  putStrLn (phase ++ ": external fls and icat independently verified names and complete bytes")

main :: IO ()
main = do
  [probe, mkfs, fsck, dump, fls, icat, istat, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        saved = root </> "saved.img"
        numbered = root </> "numbered.img"
        protected = root </> "protected.img"
        restored = root </> "restored.img"
        invoke op input output = runTool probe ([op, input, output] ++ concatMap frameArgs frames)
        frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
    forM_ frames (makeFrame ffmpeg root)
    withBinaryFile original WriteMode (`hSetFileSize` (16 * 1024 * 1024))
    putStr =<< runTool mkfs ["-P", "none", "-K", "-s", "512", "-c", "1K", "-L", "FIXTURE", original]
    before <- B.readFile original
    clean fsck original 1 0
    initial <- runTool dump [original]
    putStr initial
    let free output = read (field "Free Clusters:" output) :: Integer
        clusterBytes = read (field "Cluster size:" initial) :: Integer
        geometry = "boot: sectors=" ++ field "Volume Length(sectors):" initial
          ++ " fat=" ++ field "FAT Offset(sector offset):" initial ++ "+" ++ field "FAT Length(sectors):" initial
          ++ " heap=" ++ field "Cluster Heap Offset (sector offset):" initial ++ " clusters=" ++ field "Cluster Count:" initial
          ++ " root=" ++ field "Root Cluster (cluster offset):" initial ++ " sectors/cluster=" ++ field "Sectors per Cluster:" initial
          ++ "; bitmap=" ++ field "Bitmap start cluster:" initial ++ "+" ++ field "Bitmap size:" initial ++ " bytes"
        mounted op input output = do
          observed <- invoke op input output
          check "production exFAT mount agrees with independent dump geometry" (geometry `elem` lines observed)
          putStr observed
    mounted "save" original saved
    savedBytes <- B.readFile saved
    clean fsck saved 3 3
    after <- runTool dump [saved]
    putStr after
    check "external boot geometry and bitmap entry are unchanged"
      (all (\label -> field label initial == field label after)
        ["Volume Length(sectors):", "FAT Offset(sector offset):", "FAT Length(sectors):",
         "Cluster Heap Offset (sector offset):", "Cluster Count:", "Root Cluster (cluster offset):",
         "Bytes per Sector:", "Sectors per Cluster:", "Bitmap start cluster:", "Bitmap size:"])
    check "both boot regions remain unchanged" (B.take (24 * 512) before == B.take (24 * 512) savedBytes)
    sizes <- mapM (fmap (toInteger . B.length) . B.readFile . (root </>) . filename) frames
    check "bitmap's external free cluster count reflects two new directories and all JPEG data"
      (free initial - free after == 2 + sum [(n + clusterBytes - 1) `div` clusterBytes | n <- sizes])
    verify dump fls icat istat root saved "saved" False
    mounted "save-session" original numbered
    numberedBytes <- B.readFile numbered
    clean fsck numbered 3 3
    numberedDump <- runTool dump [numbered]
    check "numbered save allocates the same number of clusters" (free numberedDump == free after)
    check "numbered save preserves both boot regions" (B.take (24 * 512) before == B.take (24 * 512) numberedBytes)
    verify dump fls icat istat root numbered "numbered" False
    mounted "verify" numbered "-"
    selected <- runTool dump ["-d", '/' : member (frames !! 1), numbered]
    position <- case fields "Position:" selected of
      primary : _ -> pure (read primary :: Int)
      _ -> ioError (userError "missing primary file entry position")
    mounted "protect" numbered protected
    clean fsck protected 3 3
    verify dump fls icat istat root protected "protected" True
    protectedBytes <- B.readFile protected
    check "protection changes only the attribute and directory checksum bytes"
      (B.length protectedBytes == B.length numberedBytes &&
       B.take (position + 2) protectedBytes == B.take (position + 2) numberedBytes &&
       B.index numberedBytes (position + 4) == 0x20 && B.index protectedBytes (position + 4) == 0x21 &&
       B.drop (position + 5) protectedBytes == B.drop (position + 5) numberedBytes)
    mounted "unprotect" protected restored
    clean fsck restored 3 3
    verify dump fls icat istat root restored "restored" False
    mounted "verify" restored "-"
    check "removing protection restores the complete image" . (== numberedBytes) =<< B.readFile restored
    check "independent original was unchanged" . (== before) =<< B.readFile original
