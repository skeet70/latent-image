{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import BootCard (FatKind (..), Volume (..), mountRom)
import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import Data.Bits ((.&.), (.|.))
import qualified Data.ByteString as B
import Data.Char (isSpace, toUpper)
import Data.List (isInfixOf, sort)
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
  temporary <- getTemporaryDirectory
  let acquire = do
        (root, handle) <- openTempFile temporary "playback-fat-fixture"
        hClose handle
        removeFile root
        createDirectory root
        pure root
  bracket acquire removeDirectoryRecursive action

data Frame = Frame { filename :: FilePath, width :: Int, height :: Int }

frames :: [Frame]
frames = [Frame "DSCF0001.JPG" 320 240, Frame "DSCF0002.JPG" 352 256, Frame "DSCF0003.JPG" 384 288]

member :: FilePath -> String
member name = "::/DCIM/100_FUJI/" ++ name

makeFrame :: FilePath -> FilePath -> Frame -> IO ()
makeFrame ffmpeg root frame = do
  let path = root </> filename frame
      scene = "testsrc2=size=" ++ show (width frame) ++ "x" ++ show (height frame) ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", path]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-f", "null", "-"]
  bytes <- B.readFile path
  putStrLn (filename frame ++ ": " ++ show (width frame, height frame) ++ ", " ++ show (B.length bytes) ++ " encoded bytes")

mountFixture :: FilePath -> IO (B.ByteString, Volume)
mountFixture path = do
  bytes <- B.readFile path
  volume <- either (ioError . userError) pure (mountRom bytes)
  check "mformat generated a 16 MiB FAT16 superfloppy with two 512-byte-sector FAT copies"
    (B.length bytes == 16 * 1024 * 1024 && fatKind volume == Fat16 && B.index bytes 11 == 0 &&
     B.index bytes 12 == 2 && B.index bytes 16 == 2 && firstFat volume > 0 &&
     even (rootLocation volume - firstFat volume))
  pure (bytes, volume)

geometryArgs :: Volume -> [String]
geometryArgs volume = map show
  [firstFat volume, rootLocation volume, dataStart volume, clusterSectors volume, clusterLimit volume, rootEntries volume]

attributes :: FilePath -> FilePath -> [FilePath] -> IO [String]
attributes mattrib card names = mapM one names
  where
    one name = do
      output <- runTool mattrib ["-i", card, "-X", member name]
      let flags = sort (map toUpper (filter (not . isSpace) output))
      check ("mattrib returns attribute letters for " ++ name ++ ": " ++ output) (all (`elem` ("AHRS" :: String)) flags)
      pure flags

extractAll :: FilePath -> FilePath -> FilePath -> String -> [FilePath] -> IO ()
extractAll mcopy root card phase names = forM_ names $ \name -> do
  let destination = root </> (phase ++ "-" ++ name)
  _ <- runTool mcopy ["-i", card, member name, destination]
  actual <- B.readFile destination
  expected <- B.readFile (root </> name)
  check ("mtools extracted exact " ++ phase ++ " bytes of " ++ name) (actual == expected)

oneProtectionBit :: B.ByteString -> B.ByteString -> IO Int
oneProtectionBit before after = do
  check "protection preserves image length" (B.length before == B.length after)
  let offset = length (takeWhile id (B.zipWith (==) before after))
  check "protection changes one attribute byte" (offset < B.length before)
  let old = B.index before offset
      new = B.index after offset
  check "the changed bit is FAT read-only" (old .&. 1 == 0 && new == old .|. 1)
  check "all other image bytes match" (B.drop (offset + 1) before == B.drop (offset + 1) after)
  pure offset

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, mattrib, ffmpeg] <- getArgs >>= mapM makeAbsolute
  withScratch $ \root -> do
    let original = root </> "original.img"
        protected = root </> "protected.img"
        restored = root </> "restored.img"
        names = map filename frames ++ ["NOTE.TXT"]
        frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
        invoke operation input output volume =
          runTool probe ([operation, input, output] ++ geometryArgs volume ++ concatMap frameArgs frames)
    forM_ frames (makeFrame ffmpeg root)
    B.writeFile (root </> "NOTE.TXT") "independent non-JPEG marker\n"
    _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    forM_ names $ \name -> do
      _ <- runTool mcopy ["-i", original, root </> name, member name]
      pure ()
    listing <- runTool mdir ["-i", original, "-b", "::/DCIM/100_FUJI"]
    check "mtools lists the JPEGs and unrelated file" (all (`isInfixOf` listing) names)
    (before, volume) <- mountFixture original
    putStrLn ("parsed FAT geometry: " ++ show volume)
    beforeFlags <- attributes mattrib original names
    check "initial frames are not protected" (all ('R' `notElem`) beforeFlags)
    extractAll mcopy root original "original" names

    putStr =<< invoke "protect" original protected volume
    (protectedBytes, protectedVolume) <- mountFixture protected
    check "protected media has the same parsed geometry" (protectedVolume == volume)
    offset <- oneProtectionBit before protectedBytes
    afterFlags <- attributes mattrib protected names
    let expectedFlags = [if index == (1 :: Int) then sort ('R' : flags) else flags | (index, flags) <- zip [0..] beforeFlags]
    check "mtools sees protection of only the selected second JPEG" (afterFlags == expectedFlags)
    extractAll mcopy root protected "protected" names

    putStr =<< invoke "unprotect" protected restored protectedVolume
    (restoredBytes, restoredVolume) <- mountFixture restored
    check "unprotected media has the same parsed geometry" (restoredVolume == volume)
    check "unprotect restores the complete original image" (restoredBytes == before)
    check "independent input image was not modified" . (== before) =<< B.readFile original
    restoredFlags <- attributes mattrib restored names
    check "mtools confirms restored original attributes" (restoredFlags == beforeFlags)
    extractAll mcopy root restored "restored" names
    putStrLn ("mtools attributes: " ++ show beforeFlags ++ " -> " ++ show afterFlags ++ " -> " ++ show restoredFlags)
    putStrLn ("only read-only bit at byte " ++ show offset ++ " changed; all four extracted files and restored image match exactly")
