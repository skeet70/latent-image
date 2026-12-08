module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.List (isPrefixOf, sort)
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
        (root, handle) <- openTempFile temporary "mounted-application-session"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

makeFrame :: FilePath -> FilePath -> Int -> Int -> IO ()
makeFrame ffmpeg path width height = do
  let scene = "testsrc2=size=" ++ show width ++ "x" ++ show height ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  pure ()

verifyCard :: FilePath -> FilePath -> FilePath -> FilePath -> String -> [(FilePath, FilePath)] -> IO ()
verifyCard mdir mcopy root card phase members = do
  listing <- runTool mdir ["-i", card, "-b", "::/DCIM/100_FUJI"]
  check (phase ++ ": independent exact JPEG names, no erased/interrupted entry")
    (sort (map takeFileName (lines listing)) == sort (map fst members))
  forM_ members $ \(name, source) -> do
    let destination = root </> (phase ++ "-" ++ name)
    _ <- runTool mcopy ["-i", card, "::/DCIM/100_FUJI/" ++ name, destination]
    actual <- B.readFile destination
    expected <- B.readFile source
    check (phase ++ ": independent complete unchanged JPEG " ++ name) (actual == expected)

retainedHeader :: Int -> B.ByteString -> IO ()
retainedHeader file bytes = do
  let word at = fromIntegral (B.index bytes at) + 256 * fromIntegral (B.index bytes (at+1)) :: Int
      checksum = sum (map fromIntegral (B.unpack (B.take 16 bytes))) `mod` (256 :: Int)
  check "synthetic retained header plus ordinary backing body size" (B.length bytes == 16 + 0x118)
  check "driver-retained header not rewound by erase or interruption" (word 0 == file && word 2 == 100 && checksum == 0)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        erased = root </> "erased.img"
        cold = root </> "cold-save.img"
        retained = root </> "retained-settings"
        nextRetained = root </> "next-retained-settings"
        first = root </> "prepared-first.jpg"
        second = root </> "prepared-second.jpg"
        invoke op input output prior next selection = do
          observation <- runTool probe [op, input, output, prior, next, selection, first, second]
          putStr observation
          pure observation
    makeFrame ffmpeg first 320 240
    makeFrame ffmpeg second 416 304
    _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    before <- B.readFile original
    warm <- invoke "warm" original erased "-" retained "-"
    survivor <- case [drop 14 line | line <- lines warm, "survivor path " `isPrefixOf` line] of
      [path] -> pure path
      _ -> ioError (userError "missing or repeated positive saved survivor path")
    check "exact full JPEG identity from SaveSession saved_path" (survivor == "A:/DCIM/100_FUJI/DSCF0001.JPG")
    verifyCard mdir mcopy root erased "erased" [(takeFileName survivor, first)]
    coldBacking <- B.readFile retained
    retainedHeader 3 coldBacking
    erasedBytes <- B.readFile erased
    _ <- invoke "cold" erased cold retained nextRetained survivor
    verifyCard mdir mcopy root cold "cold" [(takeFileName survivor, first), ("DSCF0004.JPG", second)]
    afterCold <- B.readFile nextRetained
    retainedHeader 4 afterCold
    check "cold capture settings body remains the accepted backing bytes" (B.drop 16 afterCold == B.drop 16 coldBacking)
    _ <- invoke "blocked" erased "-" retained "-" survivor
    check "original independently formatted card unchanged" . (== before) =<< B.readFile original
    check "cold and blocked probes did not modify their input card" . (== erasedBytes) =<< B.readFile erased
    check "cold and blocked probes did not modify their retained settings input" . (== coldBacking) =<< B.readFile retained
