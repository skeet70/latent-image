module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
import Data.Char (isDigit, isSpace, toUpper)
import Data.List (dropWhileEnd, isSuffixOf, sort)
import System.Directory (copyFile, createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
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
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "independent-frame-erase"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

makeJpeg :: FilePath -> FilePath -> Int -> Int -> IO ()
makeJpeg ffmpeg path width height = do
  let scene = "testsrc2=size=" ++ show width ++ "x" ++ show height ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
        "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  pure ()

-- Synthetic CCD-RAW header fields 0x54/0x58 describe an independently
-- generated JPEG at byte 144. This is not a camera capture or sensor payload.
raf :: B.ByteString -> B.ByteString
raf jpeg = B.concat
  [ B.pack [70,85,74,73,70,73,76,77,67,67,68,45,82,65,87,32], B.replicate (0x54 - 16) 0
  , L.toStrict (BB.toLazyByteString (BB.word32BE 144 <> BB.word32BE (fromIntegral (B.length jpeg))))
  , B.replicate (144 - 0x5c) 0x6d, jpeg, B.pack [0x72,0xff,0xd8,0x23]
  ]

target, sibling :: FilePath
target = "DSCF0002.RAF"
sibling = "DSCF0002.JPG"

names, survivors :: [FilePath]
names = ["DSCF0001.JPG", sibling, "NOTE.TXT", target, "DSCF0003.JPG"]
survivors = filter (/= target) names

member :: FilePath -> String
member name = "::/DCIM/100_FUJI/" ++ name

makeFiles :: FilePath -> FilePath -> IO ()
makeFiles ffmpeg root = do
  forM_ [("DSCF0001.JPG",320,240),(sibling,352,256),("DSCF0003.JPG",384,288)] $ \(name,w,h) ->
    makeJpeg ffmpeg (root </> name) w h
  jpeg <- B.readFile (root </> "DSCF0001.JPG")
  let original = raf jpeg
  check "selected RAF spans clusters" (B.length original > 512)
  B.writeFile (root </> target) original
  B.writeFile (root </> "NOTE.TXT") (B.pack [110,111,116,32,97,32,112,104,111,116,111,10])
  putStrLn ("synthetic selected RAF: " ++ show (B.length original) ++ " bytes")

extractAll :: FilePath -> FilePath -> FilePath -> String -> [FilePath] -> IO ()
extractAll mcopy root image phase selected = forM_ selected $ \name -> do
  let destination = root </> (phase ++ "-" ++ name)
  _ <- runTool mcopy ["-i", image, member name, destination]
  actual <- B.readFile destination
  expected <- B.readFile (root </> name)
  check ("independent mtools extraction matches " ++ name ++ ": " ++ phase) (actual == expected)

listing :: FilePath -> FilePath -> [FilePath] -> IO ()
listing mdir image expected = do
  output <- runTool mdir ["-i", image, "-b", "::/DCIM/100_FUJI"]
  check "independently listed exactly the expected members" (sort (map takeFileName (lines output)) == sort expected)

attributes :: FilePath -> FilePath -> FilePath -> IO String
attributes mattrib image name = do
  output <- runTool mattrib ["-i", image, "-X", member name]
  let flags = sort (map toUpper (filter (not . isSpace) output))
  check ("independent attribute letters for " ++ name) (all (`elem` ("AHRS" :: String)) flags)
  pure flags

freeBytes :: FilePath -> FilePath -> IO Integer
freeBytes mdir image = do
  output <- runTool mdir ["-i", image, "::/DCIM/100_FUJI"]
  case [filter isDigit row | row <- lines output, "bytes free" `isSuffixOf` dropWhileEnd isSpace row] of
    [digits] | not (null digits) -> pure (read digits)
    _ -> ioError (userError ("missing mdir free allocation count: " ++ output))

word16 :: B.ByteString -> Int -> Int
word16 image at = fromIntegral (B.index image at) + 256 * fromIntegral (B.index image (at + 1))

checkFatCopies :: B.ByteString -> IO ()
checkFatCopies image = do
  let bytes = word16 image 11
      start = word16 image 14 * bytes
      lengthBytes = word16 image 22 * bytes
  check "both independent FAT copies agree" (B.index image 16 == 2 && lengthBytes > 0 &&
    B.take lengthBytes (B.drop start image) == B.take lengthBytes (B.drop (start + lengthBytes) image))

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, mattrib, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    makeFiles ffmpeg root
    let original = root </> "original.img"
        noConfirm = root </> "no-confirm.img"
        protected = root </> "protected.img"
        protectedRefusal = root </> "protected-refusal.img"
        openRefusal = root </> "open-refusal.img"
        erased = root </> "erased.img"
        invoke op input output = runTool probe [op,input,output,root] >>= putStr
        unchanged label input output = do
          a <- B.readFile input
          b <- B.readFile output
          check (label ++ ": complete image unchanged") (a == b)
    _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    forM_ names $ \name -> do
      _ <- runTool mcopy ["-i", original, root </> name, member name]
      pure ()
    listing mdir original names
    extractAll mcopy root original "original" names
    before <- B.readFile original
    checkFatCopies before
    initialFlags <- mapM (attributes mattrib original) names
    check "all original files are unprotected" (all ('R' `notElem`) initialFlags)
    freeBefore <- freeBytes mdir original

    invoke "leave" original noConfirm
    unchanged "FRAME leave before OK" original noConfirm
    copyFile original protected
    _ <- runTool mattrib ["-i", protected, "+r", member target]
    protectedFlags <- mapM (attributes mattrib protected) names
    check "independent protection sets only selected RAF read-only" (protectedFlags ==
      [if name == target then sort ('R':flags) else flags | (name,flags) <- zip names initialFlags])
    invoke "protected" protected protectedRefusal
    unchanged "protected refusal" protected protectedRefusal
    invoke "in-use" original openRefusal
    unchanged "open-handle refusal" original openRefusal

    invoke "delete" original erased
    putStrLn "reopening erased image in a fresh mounted process"
    invoke "verify" erased "-"
    listing mdir erased survivors
    extractAll mcopy root erased "erased" survivors
    actualFlags <- mapM (attributes mattrib erased) survivors
    check "survivor attributes unchanged" (actualFlags == [flags | (name,flags) <- zip names initialFlags, name /= target])
    (missing, _, _) <- readCreateProcessWithExitCode (proc mcopy ["-i", erased, member target, root </> "missing.RAF"]) ""
    check "independent mcopy cannot extract deleted RAF" (missing /= ExitSuccess)
    after <- B.readFile erased
    checkFatCopies after
    freeAfter <- freeBytes mdir erased
    let clusterBytes = toInteger (word16 before 11 * fromIntegral (B.index before 13))
    targetBytes <- toInteger . B.length <$> B.readFile (root </> target)
    check "fixture has 512-byte clusters" (clusterBytes == 512)
    let released = ((targetBytes + clusterBytes - 1) `div` clusterBytes) * clusterBytes
    check "independent free allocation increased by exactly the removed file's clusters" (freeAfter - freeBefore == released)
    check "independent input image remains unchanged" . (== before) =<< B.readFile original
    putStrLn ("mtools confirms only " ++ target ++ " removed, same-stem sibling and all unrelated bytes intact; " ++ show released ++ " allocation bytes released (" ++ show freeBefore ++ " -> " ++ show freeAfter ++ ")")
