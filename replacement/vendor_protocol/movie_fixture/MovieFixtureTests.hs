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

movies :: [Movie]
movies = [Movie "DSCF0001.MOV" 160 120 44100 440, Movie "OtherMovie.MoV" 192 144 48000 880]

member :: FilePath -> String
member name = "::/DCIM/100_FUJI/" ++ name

makeMovie :: FilePath -> FilePath -> Movie -> IO ()
makeMovie ffmpeg root movie = do
  let size = show (width movie) ++ "x" ++ show (height movie)
      tone = "sine=frequency=" ++ show (frequency movie) ++ ":sample_rate=" ++ show (rate movie)
  _ <- run ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=" ++ size ++ ":rate=15",
        "-f", "lavfi", "-i", tone, "-t", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1",
        "-c:a", "pcm_s16le", "-ac", "2", "-ar", show (rate movie), "-movflags", "+faststart", "-f", "mov", root </> filename movie]
  pure ()

probeFields :: FilePath -> FilePath -> Movie -> IO [String]
probeFields ffprobe file movie = do
  let stream selector properties = lines <$> run ffprobe ["-v", "error", "-select_streams", selector,
        "-show_entries", "stream=" ++ properties, "-of", "default=noprint_wrappers=1:nokey=1", file]
  video <- stream "v:0" "codec_name,width,height"
  audio <- stream "a:0" "codec_name,sample_rate,channels"
  check "independent ffprobe H.264 dimensions" (video == ["h264", show (width movie), show (height movie)])
  check "independent ffprobe stereo PCM rate" (audio == ["pcm_s16le", show (rate movie), "2"])
  pure (file : drop 1 video ++ drop 1 audio)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, ffmpeg, ffprobe] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let image = root </> "movies.img"
        extracted = root </> "extracted"
        jpg = "DSCF0001.JPG"
        raf = "DSCF0001.RAF"
        mp4 = "SKIP.MP4"
        broken = "BROKEN.MOV"
        members = [jpg, "DSCF0001.MOV", raf, mp4, "OtherMovie.MoV", broken]
    forM_ movies (makeMovie ffmpeg root)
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
    listing <- run mdir ["-i", image, "-b", "::/DCIM/100_FUJI"]
    check "independent catalog lists all files and the MOV-named directory"
      (sort (map (takeFileName . reverse . dropWhile (== '/') . reverse) (lines listing)) == sort ("DIR.MOV" : members))
    before <- B.readFile image
    createDirectory extracted
    fields <- mapM (\movie -> do
      let input = root </> filename movie
          file = extracted </> filename movie
      _ <- run mcopy ["-i", image, member (filename movie), file]
      check "independently extracted MOV bytes match original" =<< ((==) <$> B.readFile file <*> B.readFile input)
      probeFields ffprobe file movie) movies
    putStr =<< run probe (image : concat fields)
    check "read-only mounted browsing leaves the entire image unchanged" . (== before) =<< B.readFile image
    putStrLn "mtools and ffprobe independently verified both H.264/stereo PCM MOVs; mounted selection/readback left the full image unchanged"
