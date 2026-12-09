{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.List (sort)
import System.Directory (copyFile, createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
import System.IO (hClose, openTempFile)
import System.Process (proc, readCreateProcessWithExitCode)

check :: String -> Bool -> IO ()
check label passed = unless passed (putStrLn ("FAIL: " ++ label) >> exitFailure)

run :: FilePath -> [String] -> IO String
run tool arguments = do
  (code, out, err) <- readCreateProcessWithExitCode (proc tool arguments) ""
  check (takeFileName tool ++ " " ++ unwords arguments ++ ": " ++ err ++ out) (code == ExitSuccess)
  pure out

withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "mounted-movies"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Movie = Movie { filename :: FilePath, width :: Int, height :: Int, rate :: Int, frequency :: Int }

firstMovie :: Movie
firstMovie = Movie "DSCF0001.MOV" 160 120 44100 440

movies :: [Movie]
movies = [firstMovie, Movie "OtherMovie.MoV" 192 144 48000 880]

member :: FilePath -> String
member name = "::/DCIM/100_FUJI/" ++ name

makeMovie :: FilePath -> FilePath -> Movie -> [String] -> IO ()
makeMovie ffmpeg root movie timeline = do
  let size = show (width movie) ++ "x" ++ show (height movie)
      tone = "aevalsrc=0.1*sin(2*PI*" ++ show (frequency movie) ++ "*t)|0.2*sin(2*PI*" ++ show (frequency movie + 137) ++ "*t):s=" ++ show (rate movie) ++ ":c=stereo"
  _ <- run ffmpeg (["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=" ++ size ++ ":rate=15",
        "-f", "lavfi", "-i", tone, "-t", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1",
        "-vf", "select=not(eq(n\\,4))", "-fps_mode", "vfr",
        "-g", "7", "-c:a", "pcm_s16le", "-ac", "2", "-ar", show (rate movie)]
        ++ timeline ++ ["-movflags", "+faststart", "-f", "mov", root </> filename movie])
  pure ()

probeFields :: FilePath -> FilePath -> Movie -> IO [String]
probeFields ffprobe file movie = do
  let stream selector properties = lines <$> run ffprobe ["-v", "error", "-select_streams", selector,
        "-show_entries", "stream=" ++ properties, "-of", "default=noprint_wrappers=1:nokey=1", file]
  video <- stream "v:0" "codec_name,width,height"
  audio <- stream "a:0" "codec_name,sample_rate,channels"
  check "independent ffprobe H.264 dimensions" (video == ["h264", show (width movie), show (height movie)])
  check "independent ffprobe stereo PCM rate" (audio == ["pcm_s16le", show (rate movie), "2"])
  config <- run ffprobe ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=extradata",
    "-show_data", "-of", "default=noprint_wrappers=1:nokey=1", file]
  writeFile (file ++ ".avcc") config
  forM_ [("v:0", ".video"), ("a:0", ".audio")] $ \(selector, suffix) -> do
    timebase <- stream selector "time_base"
    ident <- stream selector "id"
    packets <- run ffprobe ["-v", "error", "-select_streams", selector, "-show_entries",
      "packet=pts,dts,duration,size,pos,flags", "-of", "csv=p=0", file]
    writeFile (file ++ suffix) (unlines (timebase ++ ident) ++ packets)
  pure (file : drop 1 video ++ drop 1 audio)

main :: IO ()
main = do
  [probe, mounted, mformat, mmd, mcopy, mdir, ffmpeg, ffprobe] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let image = root </> "movies.img"
        extracted = root </> "extracted"
        jpg = "DSCF0001.JPG"
        raf = "DSCF0001.RAF"
        mp4 = "SKIP.MP4"
        broken = "BROKEN.MOV"
        members = [jpg, "DSCF0001.MOV", raf, mp4, "OtherMovie.MoV", broken]
    forM_ movies $ \movie -> makeMovie ffmpeg root movie ["-bf", "0", "-use_editlist", "0"]
    _ <- run ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=1",
        "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", root </> jpg]
    -- A filename-only RAF control. Its metadata is not inspected by this fixture.
    B.writeFile (root </> raf) "synthetic non-movie sibling"
    copyFile (root </> "DSCF0001.MOV") (root </> mp4)
    complete <- B.readFile (root </> "DSCF0001.MOV")
    B.writeFile (root </> broken) (B.take (B.length complete - 15) complete)
    _ <- run mformat ["-i", image, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- run mmd ["-i", image, "::/DCIM"]
    _ <- run mmd ["-i", image, "::/DCIM/100_FUJI"]
    forM_ members $ \name -> do
      _ <- run mcopy ["-i", image, root </> name, member name]
      pure ()
    _ <- run mmd ["-i", image, member "DIR.MOV"]
    -- Keep a complete metadata-readable file whose first chunk points outside mdat.
    let (prefix, table) = B.breakSubstring "stco" complete
    check "fixture contains a chunk offset table" (B.length table >= 16)
    let corrupt = prefix <> B.take 12 table <> B.replicate 4 0 <> B.drop 16 table
    B.writeFile (root </> "OFFSET.MOV") corrupt
    _ <- run mmd ["-i", image, member "BADPACK"]
    _ <- run mcopy ["-i", image, root </> "OFFSET.MOV", member "BADPACK/OFFSET.MOV"]
    let (configPrefix, configRecord) = B.breakSubstring "avcC" complete
    check "fixture contains AVC configuration with four-byte lengths"
      (B.length configRecord >= 9 && B.index configRecord 8 == 0xff)
    B.writeFile (root </> "AVCC.MOV") (configPrefix <> B.take 8 configRecord <> B.singleton 0xfe <> B.drop 9 configRecord)
    _ <- run mcopy ["-i", image, root </> "AVCC.MOV", member "BADPACK/AVCC.MOV"]
    makeMovie ffmpeg root (firstMovie {filename = "EDITS.MOV"}) ["-bf", "0", "-use_editlist", "1"]
    makeMovie ffmpeg root (firstMovie {filename = "REORDER.MOV"}) ["-bf", "2", "-use_editlist", "0"]
    forM_ ["EDITS.MOV", "REORDER.MOV"] $ \name -> do
      _ <- run mcopy ["-i", image, root </> name, member ("BADPACK/" ++ name)]
      pure ()
    listing <- run mdir ["-i", image, "-b", "::/DCIM/100_FUJI"]
    check "independent catalog lists all files and the MOV-named directory"
      (sort (map (takeFileName . reverse . dropWhile (== '/') . reverse) (lines listing)) == sort ("BADPACK" : "DIR.MOV" : members))
    before <- B.readFile image
    createDirectory extracted
    fields <- mapM (\movie -> do
      let input = root </> filename movie
          file = extracted </> filename movie
      _ <- run mcopy ["-i", image, member (filename movie), file]
      check "independently extracted MOV bytes match original" =<< ((==) <$> B.readFile file <*> B.readFile input)
      _ <- run ffmpeg ["-hide_banner", "-loglevel", "error", "-i", file, "-map", "0:v:0", "-fps_mode", "passthrough",
        "-pix_fmt", "yuv420p", "-f", "rawvideo", file ++ ".yuv"]
      _ <- run ffmpeg ["-hide_banner", "-loglevel", "error", "-i", file, "-map", "0:a:0",
        "-c:a", "pcm_s16le", "-f", "s16le", file ++ ".pcm"]
      probeFields ffprobe file movie) movies
    putStr =<< run probe (image : concat fields)
    putStr =<< run mounted ("movie-frame" : image : [extracted </> filename movie | movie <- movies])
    check "read-only mounted browsing leaves the entire image unchanged" . (== before) =<< B.readFile image
    putStrLn "mtools and ffprobe independently verified both H.264/stereo PCM MOVs; mounted selection/readback left the full image unchanged"
