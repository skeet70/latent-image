module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
import Data.List (sort)
import System.Directory (createDirectory, getTemporaryDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>), dropTrailingPathSeparator, takeFileName)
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
    -- Seed the retained profile once. Each fresh process consumes the actual
    -- driver bytes emitted by the preceding save (not the expected next pair).
    -- Mode choices and prepared image bytes remain explicit host inputs.
    let cardA = root </> "populated-a.img"
        priorA = [("DSCF6063.JPG", jpg), ("DSCF6064.JPG", jpg), ("DSCF6064.RAF", raf),
                  ("DSCF6065.JPG", jpg), ("DSCF6065.RAF", raf)]
        headerFor :: Int -> Int -> B.ByteString
        headerFor directory file =
          let prefix = L.toStrict (BB.toLazyByteString (BB.word16LE (fromIntegral file) <> BB.word16LE (fromIntegral directory))) <> B.replicate 11 0x5a
          in prefix <> B.singleton (negate (B.foldl' (+) 0 prefix))
        initialHeader = root </> "initial.header"
        numbered :: String -> String -> FilePath -> String -> String -> FilePath -> (Int, Int) -> IO (FilePath, FilePath)
        numbered operation label input priorMode mode retainedInput (directory, file) = do
          let output = root </> (label ++ ".img")
              retained = root </> (label ++ ".header")
              folder = show directory ++ "_FUJI"
              numberText = show file
              name = "DSCF" ++ replicate (4 - length numberText) '0' ++ numberText ++ if operation == "raw" then ".RAF" else ".JPG"
              supplied = if operation == "raw" then raf else jpg
              extracted = root </> (label ++ "-" ++ name)
          inputBytes <- B.readFile input
          inputHeader <- B.readFile retainedInput
          runTool probe ([operation, input, output, raf, jpg, priorMode, mode, retainedInput, retained] ++ map show [directory, file]) >>= putStr
          _ <- runTool mcopy ["-i", output, "::/DCIM/" ++ folder ++ "/" ++ name, extracted]
          check (label ++ ": exact independently extracted bytes") =<< ((==) <$> B.readFile supplied <*> B.readFile extracted)
          check (label ++ ": input card is unchanged") . (== inputBytes) =<< B.readFile input
          check (label ++ ": input header is unchanged") . (== inputHeader) =<< B.readFile retainedInput
          check (label ++ ": exact retained header bytes and checksum") . (== headerFor directory file) =<< B.readFile retained
          pure (output, retained)
        verifyFolder label image folder entries = do
          let directory = "::/DCIM/" ++ folder ++ "/"
          listing <- runTool mdir ["-i", image, "-b", directory]
          check (label ++ ": exact inventory in " ++ folder) (sort (map takeFileName (lines listing)) == sort (map fst entries))
          forM_ entries $ \(name, supplied) -> do
            let extracted = root </> (label ++ "-" ++ folder ++ "-" ++ name)
            _ <- runTool mcopy ["-i", image, directory ++ name, extracted]
            check (label ++ ": preserved bytes of " ++ name) =<< ((==) <$> B.readFile supplied <*> B.readFile extracted)
    _ <- runTool mformat ["-i", cardA, "-C", "-t", "256", "-h", "4", "-n", "32", "-c", "1", "::"]
    _ <- runTool mmd ["-i", cardA, "::/DCIM"]
    _ <- runTool mmd ["-i", cardA, "::/DCIM/116_FUJI"]
    forM_ priorA $ \(name, supplied) -> do
      _ <- runTool mcopy ["-i", cardA, supplied, "::/DCIM/116_FUJI/" ++ name]
      pure ()
    B.writeFile initialHeader (headerFor 116 6065)
    (b1, h1) <- numbered "raw" "b-renew-raw" card "CONT" "RENEW" initialHeader (100, 1)
    (b2, h2) <- numbered "primary" "b-renew-jpeg" b1 "RENEW" "RENEW" h1 (100, 2)
    (a1, h3) <- numbered "primary" "a-cont" cardA "RENEW" "CONT" h2 (116, 6066)
    (b3, h4) <- numbered "primary" "b-cont" b2 "CONT" "CONT" h3 (116, 6067)
    (b4, h5) <- numbered "raw" "b-renew-high-raw" b3 "CONT" "RENEW" h4 (116, 6068)
    (a2, h6) <- numbered "primary" "a-renew" a1 "RENEW" "RENEW" h5 (116, 6067)
    (b5, _) <- numbered "primary" "b-renew-after-high-raw" b4 "RENEW" "RENEW" h6 (116, 6069)
    aFolders <- runTool mdir ["-i", a2, "-b", "::/DCIM"]
    bFolders <- runTool mdir ["-i", b5, "-b", "::/DCIM"]
    check "card A retains only its original numbered folder" (map (takeFileName . dropTrailingPathSeparator) (lines aFolders) == ["116_FUJI"])
    check "card B has its initial folder and the CONT-created folder" (sort (map (takeFileName . dropTrailingPathSeparator) (lines bFolders)) == ["100_FUJI", "116_FUJI"])
    verifyFolder "final-a" a2 "116_FUJI" (priorA ++ [("DSCF6066.JPG", jpg), ("DSCF6067.JPG", jpg)])
    verifyFolder "final-b" b5 "100_FUJI" [("DSCF0001.RAF", raf), ("DSCF0002.JPG", jpg)]
    verifyFolder "final-b" b5 "116_FUJI" [("DSCF6067.JPG", jpg), ("DSCF6068.RAF", raf), ("DSCF6069.JPG", jpg)]
    putStrLn "mtools verified seven fresh-mount mixed JPEG/RAF saved paths and complete inventories, with one retained-header seed and three accepted mode changes"
    let pairPrimary = root </> "pair-primary.jpg"
        primaryDecoded = root </> "pair-primary.rgb"
        previewDecoded = root </> "pair-preview.rgb"
        pairCard = root </> "pair-input.img"
        pairHeader = root </> "pair-input.header"
        neighbors = [("DSCF0001.JPG", jpg), ("DSCF0002.RAF", raf)]
        pairMembers = [("DSCF0003.JPG", pairPrimary), ("DSCF0003.RAF", raf)]
    _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "smptebars=size=416x304:rate=1",
           "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", pairPrimary]
    forM_ [(pairPrimary, primaryDecoded), (jpg, previewDecoded)] $ \(input, output) -> do
      _ <- runTool ffmpeg ["-hide_banner", "-loglevel", "error", "-i", input, "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", output]
      pure ()
    primaryPixels <- B.readFile primaryDecoded
    previewPixels <- B.readFile previewDecoded
    check "pair primary is independently encoded and visibly distinct from RAF embedded preview"
      (B.length primaryPixels == 416 * 304 * 3 && B.length previewPixels == B.length primaryPixels && primaryPixels /= previewPixels)
    B.writeFile pairCard before
    forM_ neighbors $ \(name, input) -> do
      _ <- runTool mcopy ["-i", pairCard, input, "::/DCIM/100_FUJI/" ++ name]
      pure ()
    B.writeFile pairHeader (headerFor 100 2)
    pairBefore <- B.readFile pairCard
    forM_ ["pair-complete", "pair-first-bypass", "pair-first-interrupted", "pair-second-bypass", "pair-second-short-write", "pair-second-close-refused"] $ \operation -> do
      let output = root </> (operation ++ ".img")
          retained = root </> (operation ++ ".header")
          expectedFile = if operation == "pair-first-bypass" then 2 else 3
          jpgOnly = neighbors ++ take 1 pairMembers
      putStr =<< runTool probe [operation, pairCard, output, raf, pairPrimary, "CONT", "CONT", pairHeader, retained, "100", "3"]
      check (operation ++ ": complete retained header independently matches actual written advancement")
        . (== headerFor 100 expectedFile) =<< B.readFile retained
      case operation of
        "pair-complete" -> do
          verifyFolder operation output "100_FUJI" (neighbors ++ pairMembers)
          (next, _) <- numbered "primary" "pair-complete-next" output "CONT" "CONT" retained (100, 4)
          verifyFolder "pair-complete-next" next "100_FUJI" (neighbors ++ pairMembers ++ [("DSCF0004.JPG", jpg)])
        "pair-first-bypass" -> do
          check "first bypass preserves full input card" . (== pairBefore) =<< B.readFile output
          verifyFolder operation output "100_FUJI" neighbors
        "pair-first-interrupted" -> verifyFolder operation output "100_FUJI" neighbors
        "pair-second-bypass" -> do
          verifyFolder operation output "100_FUJI" jpgOnly
          (next, _) <- numbered "primary" "pair-incomplete-next" output "CONT" "CONT" retained (100, 4)
          verifyFolder "pair-incomplete-next" next "100_FUJI" (jpgOnly ++ [("DSCF0004.JPG", jpg)])
        secondFailure | secondFailure `elem` ["pair-second-short-write", "pair-second-close-refused"] -> do
          listing <- runTool mdir ["-i", output, "-b", "::/DCIM/100_FUJI"]
          check "second failure leaves old neighbors, successful primary and observed RAF directory entry"
            (sort (map takeFileName (lines listing)) == sort (map fst (neighbors ++ pairMembers)))
          forM_ jpgOnly $ \(name, supplied) -> do
            let extracted = root </> (operation ++ "-" ++ name)
            _ <- runTool mcopy ["-i", output, "::/DCIM/100_FUJI/" ++ name, extracted]
            check "second failure preserved independently extracted committed primary/neighbor bytes"
              =<< ((==) <$> B.readFile supplied <*> B.readFile extracted)
        _ -> error "prepared pair fixture operation"
      check (operation ++ ": source pair card unchanged") . (== pairBefore) =<< B.readFile pairCard
      check (operation ++ ": source retained header unchanged") . (== headerFor 100 2) =<< B.readFile pairHeader
    putStrLn "mtools verified distinct primary/embedded preview, common pair exact bytes, clean incomplete next basename, first suppressed/deleted, and second write/close failures retained primary"
    forM_ ["not-admitted", "bypass", "unsupported"] $ \operation -> do
      let output = root </> (operation ++ ".img")
      runTool probe [operation, card, output, raf, jpg] >>= putStr
      check (operation ++ " preserves the complete formatted card") . (== before) =<< B.readFile output
    check "input card remained unchanged" . (== before) =<< B.readFile card
    putStrLn "mtools verified one RAF-only and one JPG-only save on separate fresh images; refusals/bypass wrote neither"
