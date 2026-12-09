{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import BootCard (FatKind (..), Volume (..), mountRom)
import Control.Exception (bracket)
import Control.Monad (forM, forM_, unless, when)
import Data.Bits ((.&.), (.|.))
import qualified Data.ByteString as B
import Data.Char (isDigit, isSpace, toUpper)
import Data.List (intercalate, sort)
import System.Directory (copyFile, createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), takeFileName, splitExtension)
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

saveFrames :: [Frame]
saveFrames = [Frame "DSCF0004.JPG" 416 304, Frame "DSCF0005.JPG" 448 336]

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

-- Independently encode supplied RGB, not the bytes handed to the production
-- producer. That producer receives only the raw input and launches FFmpeg at submit.
makeCaptureFrame :: FilePath -> FilePath -> Frame -> IO ()
makeCaptureFrame ffmpeg root frame = do
  let path = root </> filename frame
      rgb = path ++ ".rgb"
      size = show (width frame) ++ "x" ++ show (height frame)
      scene = "testsrc2=size=" ++ size ++ ":rate=1"
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", scene,
         "-frames:v", "1", "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo", rgb]
  _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "rawvideo", "-pixel_format", "rgb24",
         "-video_size", size, "-framerate", "1", "-i", rgb,
         "-vf", "setsar=1", "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1",
         "-f", "image2pipe", path]
  pure ()

mountFixture :: FilePath -> FilePath -> IO (B.ByteString, Volume)
mountFixture probe path = do
  bytes <- B.readFile path
  volume <- either (ioError . userError) pure (mountRom bytes)
  check "mformat generated a FAT16 superfloppy with two 512-byte-sector FAT copies"
    (fatKind volume == Fat16 && B.index bytes 11 == 0 &&
     B.index bytes 12 == 2 && B.index bytes 16 == 2 && firstFat volume > 0 &&
     even (rootLocation volume - firstFat volume))
  actual <- runTool probe ["geometry", path, "-"]
  check ("production mount agrees with independent geometry: " ++ actual)
    (words actual == geometryFields volume)
  pure (bytes, volume)

geometryFields :: Volume -> [String]
geometryFields volume = map show
  [firstFat volume, rootLocation volume, dataStart volume, clusterSectors volume, clusterLimit volume, rootEntries volume]

attributes :: FilePath -> FilePath -> [FilePath] -> IO [String]
attributes mattrib card names = attributesAt mattrib card (map member names)

attributesAt :: FilePath -> FilePath -> [FilePath] -> IO [String]
attributesAt mattrib card paths = forM paths $ \path -> do
  output <- runTool mattrib ["-i", card, "-X", path]
  let flags = sort (map toUpper (filter (not . isSpace) output))
  check ("mattrib returns attribute letters for " ++ path ++ ": " ++ output) (all (`elem` ("AHRS" :: String)) flags)
  pure flags

extractAll :: FilePath -> FilePath -> FilePath -> String -> [FilePath] -> IO ()
extractAll mcopy root card phase names = forM_ names $ \name -> do
  let destination = root </> (phase ++ "-" ++ name)
  _ <- runTool mcopy ["-i", card, member name, destination]
  actual <- B.readFile destination
  expected <- B.readFile (root </> name)
  check ("mtools extracted exact " ++ phase ++ " bytes of " ++ name) (actual == expected)

-- ExifTool's verbose TIFF listing exposes the stored fraction rather than
-- its usual rounded or reduced numeric display.
readRawExposure :: FilePath -> FilePath -> IO [String]
readRawExposure exiftool path = do
  verbose <- runTool exiftool ["-v2", "-ExifIFD:ExposureTime", "-ExifIFD:FNumber", "-ExifIFD:ISO", path]
  let fields tag = [values | row <- lines verbose, ("|" : "|" : _ : name : "=" : values) <- [words row], name == tag]
      rational tag = case fields tag of
        [] -> pure "-"
        [values] -> case reverse values of
          ('(' : rest) : _ -> case reverse rest of
            ')' : reversed ->
              let raw = reverse reversed
              in case break (== '/') raw of
                (n, '/' : d) | not (null n) && not (null d) && all isDigit n && all isDigit d -> pure raw
                _ -> malformed tag
            _ -> malformed tag
          _ -> malformed tag
        _ -> malformed tag
      malformed tag = ioError (userError ("unexpected raw ExifTool field " ++ tag ++ " in " ++ path ++ "\n" ++ verbose))
  exposure <- rational "ExposureTime"
  aperture <- rational "FNumber"
  iso <- case fields "ISO" of
    [] -> pure "-"
    [[value]] | not (null value) && all isDigit value -> pure value
    _ -> malformed "ISO"
  pure [exposure, aperture, iso]

checkListing :: FilePath -> FilePath -> FilePath -> [FilePath] -> IO ()
checkListing mdir root card names = do
  listing <- runTool mdir ["-i", card, "-b", "::/DCIM/100_FUJI"]
  check "mtools lists exactly the expected directory members"
    (sort (map takeFileName (lines listing)) == sort names)
  forM_ names $ \name -> do
    expected <- B.length <$> B.readFile (root </> name)
    output <- runTool mdir ["-i", card, member name]
    let (stem, ext) = splitExtension name
        matches fields = case fields of
          base : suffix : size : _ ->
            base == stem && suffix == drop 1 ext && size == show expected
          _ -> False
    check ("mtools reports the exact 8.3 name and size of " ++ name ++ ": " ++ output)
      (any (matches . words) (lines output))

checkFatCopies :: B.ByteString -> Volume -> IO ()
checkFatCopies image volume = do
  let start = firstFat volume * 512
      bytes = (rootLocation volume - firstFat volume) * 512 `div` 2
  check "both FAT copies agree after saving"
    (B.take bytes (B.drop start image) == B.take bytes (B.drop (start + bytes) image))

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

dcfFixture :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
dcfFixture probe mformat mmd mcopy mdir mattrib root = do
  let original = root </> "dcf-original.img"
      protected = root </> "dcf-protected.img"
      restored = root </> "dcf-restored.img"
      jpg1 = root </> "DSCF0001.JPG"
      jpg2 = root </> "DSCF0002.JPG"
      jpg3 = root </> "DSCF0003.JPG"
      pairRaf = root </> "dcf-pair.raf"
      rawOnly = root </> "dcf-raw.raf"
      opaque = root </> "dcf-opaque.bin"
      base "" name = "::/DCIM/" ++ name
      base directory name = "::/DCIM/" ++ directory ++ "/" ++ name
      -- Synthetic RAF with one bounded embedded JPEG and distinguishing tail.
      be32 :: Int -> B.ByteString
      be32 value = B.pack [fromIntegral (value `div` (256 ^ (shift :: Int))) | shift <- [3,2,1,0]]
      makeRaf jpeg tailByte = B.concat ["FUJIFILMCCD-RAW ", B.replicate (0x54 - 16) 0,
        be32 160, be32 (B.length jpeg), B.replicate (160 - 0x5c) 0x67, jpeg, B.replicate 19 tailByte]
      files = [("116_FUJI", "DSCF6069.RAF", rawOnly), ("116_FUJI", "DSCF6070.JPG", jpg1),
               ("116_FUJI", "DSCF6071.JPG", jpg3), ("116_FUJI", "DSCF6067.JPG", jpg2),
               ("116_FUJI", "SND_6070.WAV", opaque), ("116_FUJI", "DSCF6068.JPG", jpg1),
               ("116_FUJI", "ALT_6070.RAF", pairRaf), ("116_FUJI", "BAD-6070.JPG", jpg2),
               ("116_FUJI", "SND_6070", opaque), ("116_FUJI", "SND_6070.BACKUP", opaque),
               ("116_FUJI", "DSCF0000.JPG", jpg3), ("116_FUJI", "SND_7000.WAV", opaque),
               ("100_miSc", "DSCF0002.JPG", jpg2), ("100_miSc", "dScf6070.jpg", jpg3),
               ("100_miSc", "DSCF0001.JPG", jpg1), ("115_MISC", "SND_4321.WAV", opaque),
               ("NOTDCF", "DSCF9999.JPG", jpg3), ("", "222NOTES", opaque)]
      paths = [base directory name | (directory, name, _) <- files]
      directories = ["116_FUJI", "100_miSc", "115_MISC", "NOTDCF"]
      changed = map (uncurry base) [("116_FUJI","DSCF6069.RAF"),("116_FUJI","DSCF6070.JPG"),
                                  ("116_FUJI","ALT_6070.RAF"),("116_FUJI","SND_6070.WAV"),("116_FUJI","SND_6070")]
      inspect phase card = do
        forM_ directories $ \directory -> do
          listing <- runTool mdir ["-i", card, "-b", "::/DCIM/" ++ directory]
          check "independent DCF directory listing retains every intended member"
            (sort (map takeFileName (lines listing)) == sort [name | (d,name,_) <- files, d == directory])
        forM_ files $ \(directory, name, source) -> do
          let destination = root </> (phase ++ "-" ++ directory ++ "-" ++ name)
          _ <- runTool mcopy ["-i", card, base directory name, destination]
          expected <- B.readFile source
          actual <- B.readFile destination
          check ("independent exact DCF bytes " ++ phase ++ " " ++ directory ++ "/" ++ name) (actual == expected)
        attributesAt mattrib card paths
  B.writeFile pairRaf . (`makeRaf` 0x91) =<< B.readFile jpg2
  B.writeFile rawOnly . (`makeRaf` 0x32) =<< B.readFile jpg3
  B.writeFile opaque "ordinary opaque companion fixture, not a photo\n"
  _ <- runTool mformat ["-i", original, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
  _ <- runTool mmd ["-i", original, "::/DCIM"]
  forM_ directories $ \directory -> do
    _ <- runTool mmd ["-i", original, "::/DCIM/" ++ directory]
    pure ()
  forM_ files $ \(directory, name, source) -> do
    _ <- runTool mcopy ["-i", original, source, base directory name]
    pure ()
  before <- B.readFile original
  flags <- inspect "dcf-initial" original
  check "initial object members writable" (all ('R' `notElem`) flags)
  putStr =<< runTool probe ["dcf-protect", original, protected, jpg1, pairRaf, rawOnly, jpg3]
  protectedFlags <- inspect "dcf-protected" protected
  check "mtools sees only four paired members plus RAW-only protected, excluding long backup and root file"
    (protectedFlags == [if p `elem` changed then sort ('R':f) else f | (p,f) <- zip paths flags])
  after <- B.readFile protected
  let onlyProtectionBits count actual = let differences = [(old,new) | (old,new) <- B.zip before actual, old /= new]
        in B.length before == B.length actual && length differences == count &&
           all (\(old,new) -> old .&. 1 == 0 && new == old .|. 1) differences
  check "only five read-only metadata bits changed" (onlyProtectionBits 5 after)
  putStr =<< runTool probe ["dcf-unprotect", protected, restored, jpg1, pairRaf, rawOnly, jpg3]
  restoredFlags <- inspect "dcf-restored" restored
  check "fresh independent reopening restored all exact baseline attributes" (restoredFlags == flags)
  check "entire DCF card byte-exact after grouped unprotect" . (== before) =<< B.readFile restored
  let writerCard = root </> "dcf-writer.img"
      partialCard = root </> "dcf-partial.img"
      flushCard = root </> "dcf-flush.img"
      traversalCard = root </> "dcf-traversal.img"
      unknownCard = root </> "dcf-unknown.img"
  putStr =<< runTool probe ["dcf-writer", original, writerCard]
  check "later member writer preflight leaves entire card unchanged" . (== before) =<< B.readFile writerCard
  putStr =<< runTool probe ["dcf-partial", original, partialCard]
  partial <- B.readFile partialCard
  _ <- oneProtectionBit before partial
  partialFlags <- inspect "dcf-partial" partialCard
  check "partial failure truthfully leaves only actual first member readonly"
    (partialFlags == [if p == base "116_FUJI" "DSCF6070.JPG" then sort ('R':f) else f | (p,f) <- zip paths flags])
  putStr =<< runTool probe ["dcf-flush", original, flushCard]
  flushBytes <- B.readFile flushCard
  check "failed flush does not assert rollback of second metadata write" (onlyProtectionBits 2 flushBytes)
  flushFlags <- inspect "dcf-flush" flushCard
  check "failed flush leaves two actual members readonly, only one confirmed"
    (flushFlags == [if p `elem` map (base "116_FUJI") ["DSCF6070.JPG", "SND_6070.WAV"] then sort ('R':f) else f | (p,f) <- zip paths flags])
  putStr =<< runTool probe ["dcf-traversal", original, traversalCard]
  check "second-scan read failure retains exact partial earlier write" . (== partial) =<< B.readFile traversalCard
  putStr =<< runTool probe ["dcf-unknown", original, unknownCard]
  check "unavailable refresh does not undo earlier confirmed write" . (== partial) =<< B.readFile unknownCard
  let collision = root </> "dcf-collision.img"
      refused = root </> "dcf-collision-refused.img"
  copyFile original collision
  _ <- runTool mmd ["-i", collision, "::/DCIM/116_MISC"]
  putStr =<< runTool probe ["dcf-ambiguous-directory", collision, refused]
  collisionBefore <- B.readFile collision
  check "numeric directory collision refused without writes" . (== collisionBefore) =<< B.readFile refused
  forM_ [("dcf-ambiguous-object", ["ALT_6070.JPG"]), ("dcf-jpg-thm", ["ABCD6070.THM"]),
         ("dcf-double-thm", ["ABCD6069.THM", "EFGH6069.THM"])] $ \(operation, additions) -> do
    let invalid = root </> (operation ++ "-input.img")
        invalidRefused = root </> (operation ++ "-refused.img")
    copyFile original invalid
    forM_ additions $ \name -> do
      _ <- runTool mcopy ["-i", invalid, jpg3, base "116_FUJI" name]
      pure ()
    putStr =<< runTool probe [operation, invalid, invalidRefused]
    invalidBefore <- B.readFile invalid
    check "duplicate JPG or invalid THM composition refused without writes" . (== invalidBefore) =<< B.readFile invalidRefused
  check "independent DCF source card remains unchanged" . (== before) =<< B.readFile original
  putStrLn "independent DCF mtools: all 18 paths, lengths and complete bytes match; 5 exact metadata bits protected/restored, long backup/root file untouched, write/traversal partial one bit, flush-refused two bits, writer and ambiguity/THM zero writes"

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy, mdir, mattrib, ffmpeg, exiftool] <- getArgs >>= mapM makeAbsolute
  let layouts = [(["-t", "256", "-h", "4", "-n", "32", "-c", "1"], 16 * 1024 * 1024, 1),
                 (["-t", "288", "-h", "8", "-n", "32", "-c", "4", "-r", "16"], 36 * 1024 * 1024, 4)]
  forM_ layouts $ \(formatArgs, expectedBytes, expectedSpc) -> withScratch $ \root -> do
    let original = root </> "original.img"
        protected = root </> "protected.img"
        restored = root </> "restored.img"
        saved = root </> "saved.img"
        savedBySession = root </> "saved-by-session.img"
        cancelled = root </> "cancelled.img"
        names = map filename frames ++ ["NOTE.TXT"]
        frameArgs frame = [root </> filename frame, show (width frame), show (height frame)]
        invoke operation input output selected =
          runTool probe ([operation, input, output] ++ concatMap frameArgs selected)
        invokeCapture operation input output selected =
          runTool probe ([operation, input, output, ffmpeg] ++ concatMap frameArgs selected)
        invokeSelected operation input output target selected =
          runTool probe ([operation, input, output, "A:/DCIM/100_FUJI/" ++ target] ++ concatMap frameArgs selected)
    forM_ frames (makeFrame ffmpeg root)
    when (expectedSpc == 1) $ dcfFixture probe mformat mmd mcopy mdir mattrib root
    forM_ saveFrames (makeCaptureFrame ffmpeg root)
    B.writeFile (root </> "NOTE.TXT") "independent non-JPEG marker\n"
    _ <- runTool mformat (["-i", original, "-C"] ++ formatArgs ++ ["::"])
    _ <- runTool mmd ["-i", original, "::/DCIM"]
    _ <- runTool mmd ["-i", original, "::/DCIM/100_FUJI"]
    forM_ names $ \name -> do
      _ <- runTool mcopy ["-i", original, root </> name, member name]
      pure ()
    checkListing mdir root original names
    (before, volume) <- mountFixture probe original
    check "fixture has requested distinct size and cluster geometry"
      (B.length before == expectedBytes && clusterSectors volume == expectedSpc)
    putStrLn ("parsed FAT geometry: " ++ show volume)
    beforeFlags <- attributes mattrib original names
    check "initial frames are not protected" (all ('R' `notElem`) beforeFlags)
    extractAll mcopy root original "original" names

    let played = root </> "played.img"
        cancelledProtection = root </> "cancelled-protection.img"
    putStr =<< invoke "play-requests" original played frames
    check "completed typed PLAY requests leave every image byte unchanged" . (== before) =<< B.readFile played
    putStr =<< invokeSelected "cancel-protection-request" original cancelledProtection "DSCF0002.JPG" frames
    check "metadata cancellation before protection leaves every image byte unchanged" . (== before) =<< B.readFile cancelledProtection

    putStr =<< invokeSelected "protect" original protected "DSCF0002.JPG" frames
    (protectedBytes, protectedVolume) <- mountFixture probe protected
    check "protected media has the same parsed geometry" (protectedVolume == volume)
    offset <- oneProtectionBit before protectedBytes
    afterFlags <- attributes mattrib protected names
    let expectedFlags = [if index == (1 :: Int) then sort ('R' : flags) else flags | (index, flags) <- zip [0..] beforeFlags]
    check "mtools sees protection of only the selected second JPEG" (afterFlags == expectedFlags)
    extractAll mcopy root protected "protected" names

    putStr =<< invokeSelected "unprotect" protected restored "DSCF0002.JPG" frames
    (restoredBytes, restoredVolume) <- mountFixture probe restored
    check "unprotected media has the same parsed geometry" (restoredVolume == volume)
    check "unprotect restores the complete original image" (restoredBytes == before)
    check "independent input image was not modified" . (== before) =<< B.readFile original
    restoredFlags <- attributes mattrib restored names
    check "mtools confirms restored original attributes" (restoredFlags == beforeFlags)
    extractAll mcopy root restored "restored" names
    putStrLn ("mtools attributes: " ++ show beforeFlags ++ " -> " ++ show afterFlags ++ " -> " ++ show restoredFlags)
    putStrLn ("only read-only bit at byte " ++ show offset ++ " changed; all four extracted files and restored image match exactly")

    -- Each writer gets the independently populated input, not a formatted replacement.
    -- Readback runs in a new process starting from the resulting image file.
    let added = map filename saveFrames
        savedNames = names ++ added
        verifySaved operation image phase = do
          putStr =<< (if operation `elem` ["capture-save", "capture-save-only"] then invokeCapture else invoke) operation original image saveFrames
          (savedBytes, savedVolume) <- mountFixture probe image
          check "saved media keeps the same parsed geometry" (savedVolume == volume)
          checkFatCopies savedBytes savedVolume
          putStr =<< invoke "verify-saves" image "-" (frames ++ saveFrames)
          checkListing mdir root image savedNames
          savedFlags <- attributes mattrib image savedNames
          check "preexisting attributes unchanged and new JPEGs archive only"
            (savedFlags == beforeFlags ++ replicate (length added) "A")
          extractAll mcopy root image phase savedNames
          check "independent source image remains unchanged after both saves" . (== before) =<< B.readFile original
          putStrLn (phase ++ ": mtools confirms exact names, sizes, attributes and complete bytes of " ++ show savedNames)
    verifySaved "save" saved "saved"
    verifySaved "save-session" savedBySession "saved-by-session"
    let captured = root </> "captured-by-output-lease.img"
        captureControls = root </> "capture-controls.img"
        captureInterrupted = root </> "capture-interrupted.img"
    verifySaved "capture-save" captured "captured-by-output-lease"
    when (expectedSpc == 1) $ verifySaved "capture-save-only" (root </> "capture-save-only.img") "capture-save-only"
    forM_ saveFrames $ \frame -> do
      let name = filename frame
          expected = root </> name
          actual = root </> ("captured-by-output-lease-" ++ name)
          decode path = do
            _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", path, "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", path ++ ".decoded"]
            B.readFile (path ++ ".decoded")
      left <- decode expected
      right <- decode actual
      check "independent decode of admitted output matches reference RGB and dimensions" (left == right && B.length right == width frame * height frame * 3)
    putStr =<< invokeCapture "capture-controls" original captureControls saveFrames
    check "refused and cancelled producer events leave full card unchanged" . (== before) =<< B.readFile captureControls
    putStr =<< invokeCapture "capture-interrupted" original captureInterrupted saveFrames
    (captureInterruptedBytes, captureInterruptedVolume) <- mountFixture probe captureInterrupted
    check "retired interrupted capture output keeps geometry" (captureInterruptedVolume == volume)
    checkFatCopies captureInterruptedBytes captureInterruptedVolume
    checkListing mdir root captureInterrupted names
    extractAll mcopy root captureInterrupted "capture-interrupted" names
    putStr =<< invokeCapture "capture-short-write" original "-" saveFrames
    putStr =<< invokeCapture "capture-close-failed" original "-" saveFrames
    check "capture handoff controls never mutate input card" . (== before) =<< B.readFile original

    -- Protect a newly numbered JPEG, then reopen and restore it in a fresh process.
    let savedProtected = root </> "numbered-protected.img"
        savedRestored = root </> "numbered-restored.img"
        allFrames = frames ++ saveFrames
    (sessionBytes, sessionVolume) <- mountFixture probe savedBySession
    putStr =<< invokeSelected "protect" savedBySession savedProtected "DSCF0004.JPG" allFrames
    (sessionProtected, sessionProtectedVolume) <- mountFixture probe savedProtected
    check "numbered protection preserves mounted geometry" (sessionProtectedVolume == sessionVolume)
    _ <- oneProtectionBit sessionBytes sessionProtected
    numberedFlags <- attributes mattrib savedProtected savedNames
    check "mtools sees protection on the first newly numbered file only" (numberedFlags == beforeFlags ++ ["AR", "A"])
    extractAll mcopy root savedProtected "numbered-protected" savedNames
    putStr =<< invokeSelected "unprotect" savedProtected savedRestored "DSCF0004.JPG" allFrames
    (sessionRestored, _) <- mountFixture probe savedRestored
    check "numbered protection round-trip restores the whole image" (sessionRestored == sessionBytes)

    putStr =<< invoke "save-interrupted" original cancelled saveFrames
    (cancelledBytes, cancelledVolume) <- mountFixture probe cancelled
    check "cancelled media keeps geometry" (cancelledVolume == volume)
    checkFatCopies cancelledBytes cancelledVolume
    checkListing mdir root cancelled names
    cancelledFlags <- attributes mattrib cancelled names
    check "interrupted successful save deletes only the new JPEGs" (cancelledFlags == beforeFlags)
    extractAll mcopy root cancelled "cancelled" names
    putStr =<< invoke "save-refused" original "-" saveFrames
    putStr =<< invoke "save-close-failed" original "-" saveFrames
    check "input image remains unchanged after the failure controls" . (== before) =<< B.readFile original

    let verifyNumbered operation input folder expected oldNames = do
          let output = root </> (operation ++ ".img")
              directory = "::/DCIM/" ++ folder ++ "/"
          (inputBytes, inputVolume) <- mountFixture probe input
          putStr =<< invoke operation input output saveFrames
          (outputBytes, outputVolume) <- mountFixture probe output
          check "numbered save preserves geometry" (outputVolume == inputVolume)
          checkFatCopies outputBytes outputVolume
          listing <- runTool mdir ["-i", output, "-b", directory]
          check ("mtools lists selected numbers in " ++ folder)
            (sort (map takeFileName (lines listing)) == sort (oldNames ++ expected))
          forM_ (zip expected saveFrames) $ \(chosen, frame) -> do
            let destination = root </> (operation ++ "-" ++ chosen)
            _ <- runTool mcopy ["-i", output, directory ++ chosen, destination]
            actual <- B.readFile destination
            source <- B.readFile (root </> filename frame)
            check ("mtools extracted exact chosen bytes of " ++ chosen) (actual == source)
          check "independent numbered input remains unchanged" . (== inputBytes) =<< B.readFile input
    verifyNumbered "save-ahead" original "100_FUJI" ["DSCF0008.JPG", "DSCF0009.JPG"] names
    verifyNumbered "save-renew" original "100_FUJI" ["DSCF0004.JPG", "DSCF0005.JPG"] names

    let rollover = root </> "rollover.img"
        ambiguous = root </> "ambiguous.img"
        limit = root </> "limit.img"
        priorPhoto = root </> "DSCF0001.JPG"
    B.writeFile rollover before
    _ <- runTool mmd ["-i", rollover, "::/DCIM/103_FUJI"]
    _ <- runTool mcopy ["-i", rollover, priorPhoto, "::/DCIM/103_FUJI/DSCF3999.JPG"]
    verifyNumbered "save-rollover" rollover "104_FUJI" ["DSCF4001.JPG", "DSCF4002.JPG"] []
    -- The original folder and rollover source survive the new numbered folder.
    let rolled = root </> "save-rollover.img"
    extractAll mcopy root rolled "rollover" names
    _ <- runTool mcopy ["-i", rolled, "::/DCIM/103_FUJI/DSCF3999.JPG", root </> "rollover-retained.jpg"]
    check "rollover retains the prior photo" =<<
      ((==) <$> B.readFile (root </> "rollover-retained.jpg") <*> B.readFile priorPhoto)

    B.writeFile ambiguous before
    _ <- runTool mmd ["-i", ambiguous, "::/DCIM/103_TEST"]
    putStr =<< invoke "numbering-ambiguous" ambiguous "-" saveFrames
    let ambiguousMedia = root </> "ambiguous-media.img"
    B.writeFile ambiguousMedia before
    _ <- runTool mcopy ["-i", ambiguousMedia, priorPhoto, "::/DCIM/100_FUJI/DSCF0007.MPO"]
    putStr =<< invoke "numbering-ambiguous" ambiguousMedia "-" saveFrames
    B.writeFile limit before
    _ <- runTool mmd ["-i", limit, "::/DCIM/999_FUJI"]
    _ <- runTool mcopy ["-i", limit, priorPhoto, "::/DCIM/999_FUJI/DSCF9999.JPG"]
    putStr =<< invoke "numbering-limit" limit "-" saveFrames
    putStr =<< invoke "numbering-mode" original "-" saveFrames
    putStr =<< invoke "numbering-occupied" original "-" saveFrames

    when (expectedBytes == 16 * 1024 * 1024) $ do
      let empty = root </> "empty-card-b.img"
      _ <- runTool mformat ["-i", empty, "-C", "-t", "288", "-h", "8", "-n", "32", "-c", "4", "-r", "16", "::"]
      _ <- runTool mmd ["-i", empty, "::/DCIM"]
      let runProfile operation card retainedInput chosen frame existing = do
            let image = root </> (operation ++ ".img")
                retained = root </> (operation ++ ".header")
                directory = "::/DCIM/100_FUJI/"
                destination = root </> (operation ++ "-extracted.jpg")
            (inputBytes, inputVolume) <- mountFixture probe card
            putStr =<< runTool probe [operation, card, image, retainedInput, retained, root </> filename frame]
            (outputBytes, outputVolume) <- mountFixture probe image
            check "profile save preserves independent mounted geometry" (inputVolume == outputVolume)
            checkFatCopies outputBytes outputVolume
            listing <- runTool mdir ["-i", image, "-b", directory]
            check "mtools confirms profile-selected name" (sort (map takeFileName (lines listing)) == sort (chosen : existing))
            _ <- runTool mcopy ["-i", image, directory ++ chosen, destination]
            check "profile-selected JPEG bytes match independent extraction" =<<
              ((==) <$> B.readFile destination <*> B.readFile (root </> filename frame))
            extractAll mcopy root image operation existing
            check "profile-selected JPEG is archive only" . (== ["A"]) =<< attributes mattrib image [chosen]
            check "input card remains unchanged" . (== inputBytes) =<< B.readFile card
            check "retained-header fixture contains exactly the settings header" . (== 16) . B.length =<< B.readFile retained
            pure retained
      (first, second) <- case saveFrames of
        [a, b] -> pure (a, b)
        _ -> fail "profile test needs exactly two independent JPEGs"
      header <- runProfile "profile-save" original "-" "DSCF0004.JPG" first names
      retainedBefore <- B.readFile header
      _ <- runProfile "profile-continue" empty header "DSCF0005.JPG" second []
      _ <- runProfile "profile-renew" empty header "DSCF0001.JPG" second []
      _ <- runProfile "profile-empty-cont" empty header "DSCF0001.JPG" second []
      _ <- runProfile "profile-failure" original "-" "DSCF0004.JPG" first names
      check "retained input header stays unchanged across independent processes" . (== retainedBefore) =<< B.readFile header
      putStrLn "fresh header backing on second independent card: CONT, RENEW, empty CONT and backup failure checked by independent extraction"

      let dated = root </> "dated"
          dateTags = ["IFD0:ModifyDate", "ExifIFD:DateTimeOriginal", "ExifIFD:CreateDate"]
          exposureTags = ["ExifIFD:ExposureTime", "ExifIFD:FNumber", "ExifIFD:ISO"]
          assignments = [["2024:02:03 04:05:06", "2021:01:02 03:04:05", "2023:03:04 05:06:07", "1/125", "2.8", "1600"],
                         ["2027:06:07 08:09:10", "-", "2026:05:06 07:08:09", "1/30", "5.6", "400"]]
          tagArgs = map ('-' :) (dateTags ++ exposureTags)
          writeTags values = zipWith (\tag value -> tag ++ "=" ++ if value == "-" then "" else value) tagArgs values
          readTags path = lines <$> runTool exiftool (["-f", "-s3"] ++ tagArgs ++ [path])
          datedArgs frame = [dated </> filename frame, show (width frame), show (height frame)]
          invokeDated operation input output = runTool probe ([operation, input, output] ++ concatMap datedArgs saveFrames)
          verifyAnnotated phase expectedTags = do
            let annotatedSave = root </> (phase ++ "-saved.img")
            putStr =<< invokeDated "save-session" original annotatedSave
            (annotatedBefore, annotatedVolume) <- mountFixture probe annotatedSave
            check "numbered annotated JPEGs preserve mounted geometry" (annotatedVolume == volume)
            checkFatCopies annotatedBefore annotatedVolume
            listing <- runTool mdir ["-i", annotatedSave, "-b", "::/DCIM/100_FUJI"]
            check "mtools confirms annotated saves add exactly the two numbered JPEGs"
              (sort (map takeFileName (lines listing)) == sort savedNames)
            extractAll mcopy root annotatedSave (phase ++ "-unchanged") names
            extracted <- mapM (\(frame, expected) -> do
              let source = dated </> filename frame
                  destination = root </> (phase ++ "-extracted-" ++ filename frame)
              check "independently annotated source has the expected separate fields" . (== expected) =<< readTags source
              sourceExposure <- readRawExposure exiftool source
              _ <- runTool mcopy ["-i", annotatedSave, member (filename frame), destination]
              check "independently extracted annotated JPEG is byte identical" =<<
                ((==) <$> B.readFile destination <*> B.readFile source)
              actual <- readTags destination
              check "independent ExifTool extraction preserves distinct and missing tags" (actual == expected)
              exposure <- readRawExposure exiftool destination
              check "independently extracted raw rational values and ISO are unchanged" (exposure == sourceExposure)
              pure (take 3 actual, exposure)) (zip saveFrames expectedTags)
            actual <- invokeDated "verify-recorded-exif" annotatedSave "-"
            putStr actual
            let expected = concat (zipWith (\index (dates, exposure) ->
                  ["EXIF dates " ++ show (index :: Int) ++ ": " ++ intercalate " | " dates,
                   "EXIF exposure " ++ show index ++ ": " ++ intercalate " | " exposure]) [1, 2] extracted)
            check "mounted selection matches independent EXIF dates and raw exposure values going forward then backward"
              (lines actual == expected ++ take 2 expected)
            check "recorded EXIF inspection leaves mounted card unchanged" . (== annotatedBefore) =<< B.readFile annotatedSave
            check "annotated save leaves original card unchanged" . (== before) =<< B.readFile original
            putStrLn (phase ++ ": ExifTool confirmed recorded dates, exact rational components and ISO after save/reopen")
      createDirectory dated
      forM_ (zip saveFrames assignments) $ \(frame, values) -> do
        let path = dated </> filename frame
        copyFile (root </> filename frame) path
        _ <- runTool exiftool (["-overwrite_original"] ++ writeTags values ++ [path])
        pure ()
      verifyAnnotated "dated" assignments
      _ <- runTool exiftool ["-overwrite_original", "-ExifIFD:ISO=", dated </> filename second]
      let missingIso = zipWith (\frame values -> if filename frame == filename second then take 5 values ++ ["-"] else values)
            saveFrames assignments
      verifyAnnotated "dated-missing-iso" missingIso
      putStrLn "Missing Original and ISO remain absent; no FAT date or inferred exposure fallback"
