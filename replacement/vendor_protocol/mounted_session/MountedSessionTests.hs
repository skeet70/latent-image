module Main (main) where

import Control.Exception (bracket)
import Control.Monad (forM_, unless)
import Data.Bits ((.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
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

-- Independent synthetic RAF container with an independently supplied JPEG.
-- Distinct padding makes the injected D sector failure specific to D.
makeRaf :: B.ByteString -> Int -> B.ByteString
makeRaf jpeg guard = B.concat
  [ B.pack [70,85,74,73,70,73,76,77,67,67,68,45,82,65,87,32]
  , B.replicate (0x54 - 16) 0
  , L.toStrict (BB.toLazyByteString (BB.word32BE 525 <> BB.word32BE (fromIntegral (B.length jpeg))))
  , B.replicate (525 - 0x5c) (fromIntegral guard)
  , jpeg, B.pack [0x31,0x55,0x72,0xff,0xd8,0xaa,0xcc]
  ]

verifyCard :: FilePath -> FilePath -> FilePath -> FilePath -> String -> [(FilePath, FilePath)] -> IO ()
verifyCard mdir mcopy root card phase members = do
  listing <- runTool mdir ["-i", card, "-b", "::/DCIM/100_FUJI"]
  check (phase ++ ": independent exact member names, no erased/interrupted entry")
    (sort (map takeFileName (lines listing)) == sort (map fst members))
  verifyMembers mcopy root card phase members

verifyMembers :: FilePath -> FilePath -> FilePath -> String -> [(FilePath, FilePath)] -> IO ()
verifyMembers mcopy root card phase members =
  forM_ members $ \(name, source) -> do
    let destination = root </> (phase ++ "-" ++ name)
    _ <- runTool mcopy ["-i", card, "::/DCIM/100_FUJI/" ++ name, destination]
    actual <- B.readFile destination
    expected <- B.readFile source
    check (phase ++ ": independent complete unchanged member " ++ name) (actual == expected)

retainedHeader :: Int -> B.ByteString -> IO ()
retainedHeader file bytes = do
  let word at = fromIntegral (B.index bytes at) + 256 * fromIntegral (B.index bytes (at+1)) :: Int
      checksum = sum (map fromIntegral (B.unpack (B.take 16 bytes))) `mod` (256 :: Int)
  check "synthetic retained header plus ordinary backing body size" (B.length bytes == 16 + 0x118)
  check "driver-retained header not rewound by erase or interruption" (word 0 == file && word 2 == 100 && checksum == 0)

expectedHeaderFile :: Int -> B.ByteString -> B.ByteString
expectedHeaderFile file original = prefix <> B.singleton (negate (B.foldl' (+) 0 prefix))
  where prefix = B.pack [fromIntegral file, fromIntegral (file `div` 256)] <> B.take 13 (B.drop 2 original)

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
    let number op label input prior expected = do
          let output = root </> (label ++ ".img")
              backing = root </> (label ++ "-settings")
          _ <- invoke op input output prior backing "-"
          retainedHeader expected =<< B.readFile backing
          inputCard <- B.readFile input
          check (label ++ ": configuration/reservation did not mutate card") . (== inputCard) =<< B.readFile output
          removeFile output
          pure backing
        unchanged label prior next = do
          previousBacking <- B.readFile prior
          check (label ++ ": no retained header/body writes") . (== previousBacking) =<< B.readFile next
    cont <- number "number-seed-cont" "number-cont" erased retained 3
    pickerControl <- number "number-picker-controls" "number-picker-controls" erased cont 3
    unchanged "FRAME NO navigation, unavailable/busy confirmation and BACK leave exact backing untouched" cont pickerControl
    contCold <- number "number-cont-cold" "number-cont-cold" erased cont 3
    unchanged "CONT cold load and cancelled selection" cont contCold
    contAgain <- number "number-cont-cold" "number-cont-again" erased contCold 3
    unchanged "CONT repeated cold load" contCold contAgain
    renew <- number "number-renew-assign" "number-renew" erased cont 3
    renewCold <- number "number-renew-cold" "number-renew-cold" erased renew 3
    unchanged "RENEW cold load and cancelled selection" renew renewCold
    renewAgain <- number "number-renew-cold" "number-renew-again" erased renewCold 3
    unchanged "RENEW repeated cold load" renewCold renewAgain
    reset <- number "number-change-renew" "number-reset" erased cont 0
    resetCold <- number "number-renew-after-reset" "number-reset-cold" erased reset 0
    unchanged "accepted RENEW reset survives cold load" reset resetCold
    changedCont <- number "number-change-cont" "number-changed-cont" erased reset 1
    changedContCold <- number "number-cont-after-change" "number-changed-cont-cold" erased changedCont 1
    unchanged "accepted CONT scanned pair survives cold load" changedCont changedContCold
    refused <- number "number-refused" "number-refused" erased cont 3
    unchanged "refused body write preserves old backing" cont refused
    refusedCold <- number "number-cont-cold" "number-refused-cold" erased refused 3
    unchanged "refused body write reopens CONT" refused refusedCold
    rejected <- number "number-rejected" "number-rejected" erased cont 3
    unchanged "rejected delivery still preserves assigned ordinary body" renew rejected
    returned <- number "number-return" "number-return" erased cont 3
    unchanged "confirming the already applied mode after rejection does not reset" cont returned
    retried <- number "number-retry" "number-retry" erased cont 0
    unchanged "fresh confirmation after rejection applies exactly the accepted reset" reset retried
    pending <- number "number-pending-delivery" "number-pending" erased cont 3
    unchanged "reservation refuses delivery without resetting header" renew pending
    let lifetimeCard = root </> "number-lifetime-card.img"
        lifetimeBacking = root </> "number-lifetime-settings"
    _ <- invoke "number-lifetime" erased lifetimeCard cont lifetimeBacking survivor
    retainedHeader 0 =<< B.readFile lifetimeBacking
    verifyCard mdir mcopy root lifetimeCard "number-lifetime" [(takeFileName survivor, first)]
    lifetimeCold <- number "number-renew-after-reset" "number-lifetime-cold" lifetimeCard lifetimeBacking 0
    unchanged "new mount reloads RENEW without prior mount's unretained known pair" lifetimeBacking lifetimeCold
    let playInput = root </> "play-reconcile-input.img"
        playCard = root </> "play-reconcile-card.img"
        capturedBacking = root </> "play-reconcile-captured-settings"
        reconciledBacking = root </> "play-reconcile-final-settings"
    B.writeFile playInput erasedBytes
    _ <- runTool mcopy ["-i", playInput, second, "::/DCIM/100_FUJI/DSCF0002.JPG"]
    playInputBytes <- B.readFile playInput
    playObservation <- invoke "play-reconcile" playInput playCard cont reconciledBacking capturedBacking
    check "both PLAY visits derive the same selected identity by cursor navigation" $
      [drop (length ("PLAY selected path " :: String)) line | line <- lines playObservation, "PLAY selected path " `isPrefixOf` line] == [survivor, survivor]
    check "capture published path still CONT over the lower occupied frame 2" $
      [drop (length ("PLAY-return capture path " :: String)) line | line <- lines playObservation, "PLAY-return capture path " `isPrefixOf` line] == ["A:/DCIM/100_FUJI/DSCF0004.JPG"]
    check "externally supplied output lease publishes the next CONT path on the same mount" $
      [drop (length ("PLAY-return leased capture path " :: String)) line | line <- lines playObservation, "PLAY-return leased capture path " `isPrefixOf` line] == ["A:/DCIM/100_FUJI/DSCF0005.JPG"]
    verifyCard mdir mcopy root playCard "play-reconcile"
      [(takeFileName survivor, first), ("DSCF0002.JPG", second), ("DSCF0004.JPG", second), ("DSCF0005.JPG", first)]
    initialBacking <- B.readFile cont
    capturedBytes <- B.readFile capturedBacking
    leasedBytes <- B.readFile (capturedBacking ++ ".lease")
    reconciledBytes <- B.readFile reconciledBacking
    retainedHeader 4 capturedBytes
    retainedHeader 5 leasedBytes
    retainedHeader 0 reconciledBytes
    let initialBody = B.drop 16 initialBacking
        -- Property 0x08 is the ordinary bank byte 0x9d, bit 7.
        renewBody = B.take 0x8d initialBody <> B.singleton (B.index initialBody 0x8d .|. 0x80) <> B.drop 0x8e initialBody
    check "complete intermediate retained bytes: CONT saved frame 4, RENEW already persisted" $
      capturedBytes == expectedHeaderFile 4 initialBacking <> renewBody
    check "complete subsequent retained bytes: leased CONT saved frame 5, RENEW remains persisted" $
      leasedBytes == expectedHeaderFile 5 initialBacking <> renewBody
    check "complete final retained bytes: explicit accepted RENEW reset, same ordinary body" $
      reconciledBytes == expectedHeaderFile 0 initialBacking <> renewBody
    check "PLAY and capture did not mutate their input image" . (== playInputBytes) =<< B.readFile playInput
    let inspectionInput = root </> "capture-inspection-input.img"
        inspectionCard = root </> "capture-inspection-card.img"
        inspectionBacking = root </> "capture-inspection-settings"
    B.writeFile inspectionInput erasedBytes
    _ <- runTool mcopy ["-i", inspectionInput, second, "::/DCIM/100_FUJI/DSCF0002.JPG"]
    _ <- runTool mcopy ["-i", inspectionInput, second, "::/DCIM/100_FUJI/DSCF0003.JPG"]
    inspectionInputBytes <- B.readFile inspectionInput
    inspectionObservation <- invoke "capture-inspection" inspectionInput inspectionCard cont inspectionBacking "-"
    check "exact saved path consumed even when default catalog selection is different" $
      any ("capture inspection exact path A:/DCIM/100_FUJI/DSCF0004.JPG bytes=" `isPrefixOf`) (lines inspectionObservation)
    check "refused post-save reader did not turn a successful capture into a failed save" $
      "capture inspection refused after save A:/DCIM/100_FUJI/DSCF0005.JPG" `elem` lines inspectionObservation
    check "interrupted close/delete did not inspect another file" $
      "capture inspection skipped: interrupted written-close/delete, no saved path" `elem` lines inspectionObservation
    verifyCard mdir mcopy root inspectionCard "capture-inspection"
      [("DSCF0002.JPG", second), ("DSCF0003.JPG", second), ("DSCF0004.JPG", first), ("DSCF0005.JPG", first)]
    inspectionSettings <- B.readFile inspectionBacking
    retainedHeader 6 inspectionSettings
    check "inspection leaves retained numbering and body as the three real save outcomes" $
      inspectionSettings == expectedHeaderFile 6 initialBacking <> initialBody
    check "capture inspection did not modify independent input image" . (== inspectionInputBytes) =<< B.readFile inspectionInput
    let pairInput = root </> "pair-playback-input.img"
        pairCard = root </> "pair-playback-card.img"
        pairBacking = root </> "pair-playback-settings"
        pairRaf = root </> "pair-prepared.raf"
        failureRaf = root </> "pair-failure.raf"
        committedMembers = [("DSCF0001.JPG", first), ("DSCF0002.JPG", second), ("DSCF0003.JPG", second),
                            ("DSCF0004.JPG", second), ("DSCF0004.RAF", pairRaf), ("DSCF0005.JPG", first),
                            ("DSCF0006.JPG", first)]
    preview <- B.readFile first
    primary <- B.readFile second
    check "pair primary differs from independently prepared RAW embedded JPEG" (primary /= preview)
    B.writeFile pairRaf (makeRaf preview 0xd3)
    B.writeFile failureRaf (makeRaf preview 0x71)
    B.writeFile pairInput inspectionInputBytes
    pairBefore <- B.readFile pairInput
    pairObservation <- runTool probe ["pair-playback", pairInput, pairCard, cont, pairBacking, "-", first, second, pairRaf, failureRaf]
    putStr pairObservation
    listing <- runTool mdir ["-i", pairCard, "-b", "::/DCIM/100_FUJI"]
    check "exact committed names including newer C and D primary; D RAW directory entry observed, not a committed member" $
      sort (map takeFileName (lines listing)) == sort (map fst committedMembers ++ ["DSCF0006.RAF"])
    verifyMembers mcopy root pairCard "pair-playback" committedMembers
    check "pair PLAY scope preserves exact input card and retained settings" . (== pairBefore) =<< B.readFile pairInput
    check "source CONT settings unchanged" . (== initialBacking) =<< B.readFile cont
    pairSettings <- B.readFile pairBacking
    retainedHeader 6 pairSettings
    check "numbering advances on actual primary closes, cursor adoption only on a complete group" $
      pairSettings == expectedHeaderFile 6 initialBacking <> initialBody
    let ambiguous = root </> "number-ambiguous-input.img"
    B.writeFile ambiguous erasedBytes
    _ <- runTool mmd ["-i", ambiguous, "::/DCIM/101_OTHX"]
    ambiguousBacking <- number "number-ambiguous" "number-ambiguous" ambiguous cont 3
    ambiguousCold <- number "number-renew-cold" "number-ambiguous-cold" erased ambiguousBacking 3
    unchanged "lower configuration refusal separate from accepted body" ambiguousBacking ambiguousCold
    check "original independently formatted card unchanged" . (== before) =<< B.readFile original
    check "cold and blocked probes did not modify their input card" . (== erasedBytes) =<< B.readFile erased
    check "cold and blocked probes did not modify their retained settings input" . (== coldBacking) =<< B.readFile retained
