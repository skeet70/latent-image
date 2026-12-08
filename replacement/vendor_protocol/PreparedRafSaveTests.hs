module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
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
  check (takeFileName tool ++ " " ++ unwords args ++ ": " ++ err ++ out) (code == ExitSuccess)
  pure out

withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  tmp <- getTemporaryDirectory
  let acquire = do
        (root, h) <- openTempFile tmp "prepared-raf-save"
        hClose h
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

-- Independent synthetic container, using the same public signature and embedded
-- byte-range layout as raf_fixture/RafFixtureTests.hs; no camera or sensor bytes.
makeRaf :: B.ByteString -> B.ByteString
makeRaf jpeg = B.concat
  [ B.pack [70,85,74,73,70,73,76,77,67,67,68,45,82,65,87,32]
  , B.replicate (0x54 - 16) 0
  , L.toStrict (BB.toLazyByteString (BB.word32BE 525 <> BB.word32BE (fromIntegral (B.length jpeg))))
  , B.replicate (525 - 0x5c) 0xd3
  , jpeg, B.pack [0x31,0x55,0x72,0xff,0xd8,0xaa,0xcc]
  ]

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let jpg = root </> "supplied.jpg"
        raf = root </> "supplied.raf"
        card = root </> "blank.img"
    _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=416x304:rate=1",
           "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", jpg]
    _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", jpg, "-frames:v", "1", "-f", "null", "-"]
    jpeg <- B.readFile jpg
    check "independent JPEG spans sectors" (B.length jpeg > 512 && B.take 2 jpeg == B.pack [255,216])
    B.writeFile raf (makeRaf jpeg)
    _ <- runTool mformat ["-i", card, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    forM_ ["::/DCIM", "::/DCIM/100_FUJI"] $ \directory -> do
      _ <- runTool mmd ["-i", card, directory]
      pure ()
    before <- B.readFile card
    forM_ [("raw", "DSCF0001.RAF", raf), ("primary", "DSCF0001.JPG", jpg)] $ \(operation, name, supplied) -> do
      let output = root </> (operation ++ ".img")
          extracted = root </> ("extracted-" ++ name)
      runTool probe [operation, card, output, raf, jpg] >>= putStr
      listing <- runTool mdir ["-i", output, "-b", "::/DCIM/100_FUJI"]
      check ("independent directory contains only " ++ name) (map takeFileName (lines listing) == [name])
      _ <- runTool mcopy ["-i", output, "::/DCIM/100_FUJI/" ++ name, extracted]
      expected <- B.readFile supplied
      actual <- B.readFile extracted
      check ("independent byte extraction of " ++ name) (actual == expected)
    forM_ ["not-admitted", "bypass", "unsupported"] $ \operation -> do
      let output = root </> (operation ++ ".img")
      runTool probe [operation, card, output, raf, jpg] >>= putStr
      check (operation ++ " preserves the complete formatted card") . (== before) =<< B.readFile output
    check "input card remained unchanged" . (== before) =<< B.readFile card
    putStrLn "mtools verified one RAF-only and one JPG-only save on separate fresh images; refusals/bypass wrote neither"
