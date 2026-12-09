module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Char (isSpace, toUpper)
import Data.List (sort)
import RafFixtureBytes (exifJpeg, rafOffset, raf)
import System.Directory (createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName)
import System.IO (hClose, openTempFile)
import System.Process (proc, readCreateProcessWithExitCode)

check :: String -> Bool -> IO ()
check label passed = unless passed (putStrLn ("FAIL: " ++ label) >> exitFailure)

runTool :: FilePath -> [String] -> IO String
runTool tool arguments = do
  (code, out, err) <- readCreateProcessWithExitCode (proc tool arguments) ""
  check (takeFileName tool ++ " " ++ unwords arguments ++ ": " ++ err ++ out) (code == ExitSuccess)
  pure out

withScratch :: (FilePath -> IO a) -> IO a
withScratch action = do
  tmp <- getTemporaryDirectory
  let acquire = do
        (root, h) <- openTempFile tmp "independent-raf-fixture"
        hClose h
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

makeJpeg :: FilePath -> FilePath -> Int -> Int -> IO B.ByteString
makeJpeg ffmpeg path width height = do
  let scene = "testsrc2=size=" ++ show width ++ "x" ++ show height ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  decodeJpeg ffmpeg path
  bytes <- B.readFile path
  check "ffmpeg generated a cluster-spanning baseline JPEG" (B.length bytes > 512 && B.take 2 bytes == B.pack [255,216])
  putStrLn (takeFileName path ++ ": " ++ show (width, height) ++ ", " ++ show (B.length bytes) ++ " encoded bytes")
  pure bytes

decodeJpeg :: FilePath -> FilePath -> IO ()
decodeJpeg ffmpeg path = do
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  pure ()

jpgName, rafName :: FilePath
jpgName = "DSCF0002.JPG"
rafName = "DSCF0002.RAF"

pairNames, controls :: [FilePath]
pairNames = [jpgName, "NOTE.TXT", rafName]
controls = ["PARTIAL.RAF", "NOPREV.RAF", "OUTSIDE.RAF", "OUTFILE.RAF", "SHORT.RAF", "BADHDR.RAF", "BADHDR.JPG"]

makeFiles :: FilePath -> FilePath -> IO ()
makeFiles ffmpeg root = do
  jpg <- makeJpeg ffmpeg (root </> jpgName) 352 256
  base <- makeJpeg ffmpeg (root </> "embedded-base.jpg") 416 304
  thumbnail <- makeJpeg ffmpeg (root </> "thumb.jpg") 96 64
  let thumbLength = fromIntegral (B.length thumbnail)
      embedded = exifJpeg base 80 thumbLength thumbnail
      sentinel = B.pack [0x31,0x55,0x72,0xff,0xd8,0xaa,0xcc]
      original = raf (B.length embedded) embedded sentinel
      partial = raf (B.length embedded + B.length sentinel + 40) embedded sentinel
      -- Place a separately valid JPEG immediately after the declared embedded
      -- range, with its EXIF offset still pointing to that file location.
      bare = exifJpeg base 80 thumbLength B.empty
      outside = exifJpeg base (fromIntegral (B.length bare + B.length sentinel - 12)) thumbLength B.empty
  check "APP1 segment length fits the JPEG marker" (B.length thumbnail + 88 <= 65535)
  check "constructed EXIF thumbnail starts at its independently specified byte offset"
    (B.take (B.length thumbnail) (B.drop (12 + 80) embedded) == thumbnail)
  B.writeFile (root </> "embedded.jpg") embedded
  decodeJpeg ffmpeg (root </> "embedded.jpg")
  B.writeFile (root </> "outside-embedded.jpg") outside
  B.writeFile (root </> rafName) original
  B.writeFile (root </> "PARTIAL.RAF") partial
  B.writeFile (root </> "NOPREV.RAF") (raf (B.length base) base sentinel)
  B.writeFile (root </> "OUTSIDE.RAF") (raf (B.length outside) outside (sentinel <> thumbnail))
  B.writeFile (root </> "OUTFILE.RAF") (raf (B.length outside) outside sentinel)
  B.writeFile (root </> "SHORT.RAF") (raf 20 embedded sentinel)
  B.writeFile (root </> "BADHDR.RAF") jpg
  B.writeFile (root </> "BADHDR.JPG") original
  B.writeFile (root </> "NOTE.TXT") (B.pack [110,111,116,32,97,32,112,104,111,116,111,10])
  putStrLn ("synthetic RAF: " ++ show (B.length original) ++ " original bytes, embedded JPEG " ++
            show (B.length embedded) ++ " bytes at " ++ show rafOffset ++ ", thumbnail " ++ show (B.length thumbnail) ++ " bytes")

member :: String -> FilePath -> String
member directory file = "::/DCIM/" ++ directory ++ "/" ++ file

extractAll :: FilePath -> FilePath -> FilePath -> String -> String -> [FilePath] -> IO ()
extractAll mcopy root card phase directory names = forM_ names $ \name -> do
  let destination = root </> (phase ++ "-" ++ directory ++ "-" ++ name)
  _ <- runTool mcopy ["-i", card, member directory name, destination]
  expected <- B.readFile (root </> name)
  actual <- B.readFile destination
  check ("mtools independently extracts complete " ++ name ++ " in " ++ phase) (actual == expected)

attributes :: FilePath -> FilePath -> IO [String]
attributes mattrib card = mapM one pairNames
  where
    one name = do
      output <- runTool mattrib ["-i", card, "-X", member "100_FUJI" name]
      let flags = sort (map toUpper (filter (not . isSpace) output))
      check ("mtools reports attribute letters for " ++ name) (all (`elem` ("AHRS" :: String)) flags)
      pure flags

oneProtectionBit :: B.ByteString -> B.ByteString -> IO ()
oneProtectionBit before after = do
  check "protection preserves image length" (B.length before == B.length after)
  let offset = length (takeWhile id (B.zipWith (==) before after))
  check "a selected-file protection attribute changed" (offset < B.length before)
  check "only the FAT read-only bit changed" (B.index after offset == B.index before offset + 1 &&
          B.drop (offset + 1) before == B.drop (offset + 1) after)
  putStrLn ("single read-only bit changed at image byte " ++ show offset)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, mattrib, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    makeFiles ffmpeg root
    let original = root </> "original.img"
        protectedRaf = root </> "protected-raf.img"
        protectedJpg = root </> "protected-jpg.img"
        restored = root </> "restored.img"
        invoke op input output = runTool probe [op,input,output,root] >>= putStr
        populate directory names = forM_ names $ \name -> do
          _ <- runTool mcopy ["-i", original, root </> name, member directory name]
          pure ()
        listing directory names = do
          result <- runTool mdir ["-i", original, "-b", "::/DCIM/" ++ directory]
          check "independent directory listing has exactly the intended entries"
            (sort (map takeFileName (lines result)) == sort names)
    _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    forM_ ["::/DCIM", "::/DCIM/100_FUJI", "::/DCIM/101_FUJI"] $ \directory -> do
      _ <- runTool mmd ["-i", original, directory]
      pure ()
    populate "100_FUJI" pairNames
    populate "101_FUJI" controls
    listing "100_FUJI" pairNames
    listing "101_FUJI" controls
    extractAll mcopy root original "original" "100_FUJI" pairNames
    extractAll mcopy root original "original" "101_FUJI" controls
    before <- B.readFile original
    beforeFlags <- attributes mattrib original
    check "independent pair is initially unprotected" (all ('R' `notElem`) beforeFlags)
    let verify phase path selected = do
          image <- B.readFile path
          oneProtectionBit before image
          flags <- attributes mattrib path
          check (phase ++ ": only explicitly selected file is protected")
            (flags == [if name == selected then sort ('R':old) else old | (name,old) <- zip pairNames beforeFlags])
          extractAll mcopy root path phase "100_FUJI" pairNames
    invoke "protect-raf" original protectedRaf
    verify "protected-raf" protectedRaf rafName
    invoke "protect-jpg" protectedRaf protectedJpg
    verify "protected-jpg" protectedJpg jpgName
    invoke "restore" protectedJpg restored
    check "unprotection restores the complete independent image" . (== before) =<< B.readFile restored
    check "independent input remained unchanged" . (== before) =<< B.readFile original
    invoke "verify" restored "-"
    putStrLn "mtools confirmed exact original file bytes and distinct same-stem read-only attributes; portable mounted extraction matched independently assembled RAF JPEG/thumbnail bytes"
