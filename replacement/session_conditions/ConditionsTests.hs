{-# LANGUAGE OverloadedStrings #-}

-- | ConditionsTests TABLE PLAN: synthetic read-ram captures through the session-1 decoder, both
-- polarities of every setting under both selector cases, and the committed plan against the table.
module Main (main) where

import Control.Exception (SomeException, try)
import Control.Monad (forM_, unless)
import qualified Data.Aeson as Aeson
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (isInfixOf)
import Data.Word (Word32, Word8)
import Replacement.SessionConditions
import System.Directory (createDirectoryIfMissing, getTemporaryDirectory, removePathForcibly)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.Process (readProcessWithExitCode)
import System.FilePath (takeDirectory, (</>))
import System.Posix.Process (getProcessID)

main :: IO ()
main = do
  [tablePath, planPath, binary] <- getArgs
  table <- readTable tablePath
  failures <- newIORef (0 :: Int)
  let check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      confirmed = table {tableSettings = [s {settingConfirmed = True} | s <- tableSettings table]}
      settings = tableSettings table

  committed <- Aeson.decodeStrict <$> B.readFile planPath
  check "committed plan equals the table's plan" (committed == (Aeson.decode (planJson table) :: Maybe Aeson.Value))
  let windows = planWindows table
  check "plan: selector word, one window per image, the three override cells, the three fault-log cells, the three lens communication windows, the pending startup mode"
    (map windowLength windows == [4, 0x41, 0x41, 4, 4, 1, 4, 4, 4, 16, 4, 12, 4])
  check "plan: override, fault-log, lens communication and startup mode cells" (map windowAddress (drop 3 windows) == [0x00956b8c, 0x009500ec, 0x0096b465, 0x0096ca50, 0x41acda64, 0x4167780c, 0x00973760, 0x0091a548, 0x009738b8, 0x009500f8])
  forM_ [((0, 3, 0), 0, False), ((0, 8, 0), 0, True), ((0, 3, 0), 8, True), ((0, 4, 0), 3, False)] $ \(cells, pending, update) -> do
    let outcome = decodePass confirmed (syntheticFull cells (0x41acd800, 0x05000000, 0) [1, 1, 1, 1] pending confirmed 0 1 offValue onValue)
    check ("startup mode " ++ show cells ++ " pending " ++ show pending ++ (if update then " is" else " is not") ++ " the firmware-update screen") (updateScreen outcome == update)
  forM_ [((1, 3, 0), True), ((1, 3, 1), False), ((0, 3, 0), False), ((1, 2, 0), False), ((1, 3, 2), True)] $ \(cells, armed) -> do
    let outcome = decodePass confirmed (syntheticWith cells confirmed 0 1 offValue onValue)
    check ("override " ++ show cells ++ (if armed then " armed" else " disarmed")) (overrideArmed outcome == armed)
    check ("override " ++ show cells ++ " leaves the verdict alone") (passMet outcome)
  check "plan: every window fits one read-ram request" (all ((<= 248) . windowLength) windows)
  check "plan: image windows at 0x96ccc3 and 0x96ce85" (map windowAddress (take 2 (drop 1 windows)) == [0x0096ccc3, 0x0096ce85])

  -- Selector 0 and 7 select image 1, 3 selects image 0.
  forM_ [(0, 1), (3, 0), (7, 1)] $ \(selector, active) -> do
    let label = "selector " ++ show selector ++ ": "
        run a o = decodePass confirmed (synthetic confirmed selector active a o)
    let allOff = run offValue onValue
    check (label ++ "image " ++ show active ++ " chosen") (outcomeImage allOff == active)
    check (label ++ "all off in the active image is met, whatever the other image holds") (passMet allOff)
    forM_ settings $ \s -> forM_ (onValues s) $ \on -> do
      let outcome = run (\t -> if settingId t == settingId s then on else offValue t) offValue
          rows = [(settingId t, ok) | (t, _, _, _, _, ok) <- outcomeRows outcome]
      check (label ++ settingName s ++ " = " ++ show on ++ " is not met") (not (passMet outcome))
      check (label ++ settingName s ++ " = " ++ show on ++ " fails only its own row")
        (rows == [(settingId t, settingId t /= settingId s) | t <- settings])

  let autoPowerOff = firstOf "AUTO POWER OFF row" [s | s <- settings, settingId s == 0x36]
      outside = decodePass confirmed (synthetic confirmed 0 1 (\t -> if settingId t == 0x36 then 3 else offValue t) offValue)
  check "AUTO POWER OFF value 3 is outside the mapping and not met" (not (passMet outside))
  check "AUTO POWER OFF reads bits 5..6 of byte 0x73" (settingByte autoPowerOff == 0x73 && settingShift autoPowerOff == 5 && settingWidth autoPowerOff == 2)

  let onePending = table {tableSettings = [s {settingConfirmed = settingId s /= 0xd1} | s <- settings]}
      pending = decodePass onePending (synthetic onePending 0 1 offValue offValue)
  check "the committed table has every row confirmed" (all settingConfirmed settings)
  check "a pending mapping is never met" (not (passMet pending))
  check "pending rows fail, confirmed rows pass"
    ([(settingId s, ok) | (s, _, _, _, _, ok) <- outcomeRows pending] == [(settingId s, settingId s /= 0xd1) | s <- settings])

  -- The read-ram directory: every pass is loaded at the plan's lengths; a short capture stops.
  tmp <- getTemporaryDirectory
  pid <- getProcessID
  let root = tmp </> ("session-conditions-tests-" ++ show pid)
  removePathForcibly root
  forM_ [0, 1] $ \n -> writePass root n (synthetic confirmed 0 1 offValue onValue)
  loaded <- loadPasses confirmed root
  check "two passes load" (map fst loaded == [0, 1] && all (passMet . decodePass confirmed . snd) loaded)
  (code, out, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "check exits 0 on all-off captures" (code == ExitSuccess)
  check "check prints how the stock boot must end" (bootEndReminder `elem` lines out)
  check "check prints the override as disarmed" (any (isInfixOf "30 s auto power-off override disarmed") (lines out))
  check "check prints the operation log on fault as disabled" (any (isInfixOf "operation log on fault: disabled") (lines out))
  check "check prints the lens-absent baseline" (any (isInfixOf "lens communication: lens-absent baseline") (lines out))
  check "check prints the startup mode as not the update screen" (any (isInfixOf "startup mode: not the firmware-update screen") (lines out))
  forM_ [0, 1] $ \n -> writePass root n (syntheticFull (0, 0, 0) (0x41acd800, 0x05000000, 0) [1, 1, 1, 1] 8 confirmed 0 1 offValue onValue)
  (updateCode, updateOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "a pending startup mode of 8 requires immediate battery removal"
    (updateCode /= ExitSuccess && any (isInfixOf "STOP NOW") (lines updateOut) && bootEndReminder `notElem` lines updateOut)
  forM_ [([2, 0, 0, 0], [0, 0, 0]), ([1, 0, 2, 0], [0, 0, 0]), ([0, 0, 0, 0], [0, 0, 0]),
         ([1, 0, 0, 0], [0, 0, 1]), ([1, 0, 0, 0], [1, 1, 0])] $ \(states, queue) -> do
    writePass root 0 (syntheticLensQueue [1, 0, 0, 0] [0, 0, 0] confirmed 0 1 offValue onValue)
    writePass root 1 (syntheticLensQueue states queue confirmed 0 1 offValue onValue)
    (lensCode, lensOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
    check ("a non-baseline lens pass blocks C1: " ++ show (states, queue))
      (lensCode == ExitFailure 1 && any (isInfixOf "do not boot C1") (lines lensOut))
  forM_ [((0x41acd800, 0x050e0000, 0), ExitSuccess), ((0x41acd800, 0x05010000, 0), ExitFailure 1),
         ((0x41acd800, 0x05010000, 1), ExitFailure 1), ((0x41ace000, 0x05000000, 0), ExitFailure 1)] $ \(faultLog, want) -> do
    writePass root 1 (syntheticFull (0, 3, 0) faultLog [1, 0, 0, 0] 0 confirmed 0 1 offValue onValue)
    (logCode, logOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
    check ("pre-read qualifies the fault-log setting regardless of the one-shot latch: " ++ show faultLog)
      (logCode == want && (want == ExitSuccess || any (isInfixOf "do not boot C1") (lines logOut)))
  forM_ [0, 1] $ \n -> writePass root n (syntheticWith (1, 3, 0) confirmed 0 1 offValue onValue)
  (armedCode, armedOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "an armed override warns and leaves the exit status at 0" (armedCode == ExitSuccess && any (isInfixOf "30 s auto power-off override armed") (lines armedOut))
  B.writeFile (root </> captureName 1 0x41acda64) B.empty
  (shortFaultLogCode, _, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "a short fault-log configuration capture blocks C1" (shortFaultLogCode /= ExitSuccess)
  writePass root 1 (syntheticWith (1, 3, 0) confirmed 0 1 offValue onValue)
  B.writeFile (root </> captureName 1 0x009738b8) B.empty
  (shortQueueCode, _, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "a short lens queue capture blocks C1" (shortQueueCode /= ExitSuccess)
  B.writeFile (root </> captureName 1 (windowAddress (windows !! 1))) (B.replicate 3 0)
  short <- try (loadPasses confirmed root) :: IO (Either SomeException [(Int, Pass)])
  check "a capture shorter than its window stops" (either (const True) (const False) short)
  removePathForcibly root

  count <- readIORef failures
  if count == 0 then putStrLn "session-conditions tests: ok" else exitFailure
  where
    writePass root n (Pass bytes) = forM_ (zip (planWindows' bytes) bytes) $ \(address, payload) -> do
      let path = root </> captureName n address
      createDirectoryIfMissing True (takeDirectory path)
      B.writeFile path payload
    planWindows' _ = [0x00951564, 0x0096ccc3, 0x0096ce85, 0x00956b8c, 0x009500ec, 0x0096b465, 0x0096ca50, 0x41acda64, 0x4167780c, 0x00973760, 0x0091a548, 0x009738b8, 0x009500f8]

-- | The required (off) value and the on values of each setting, from its mapping.
offValue :: Setting -> Int
offValue s = firstOf (settingName s ++ " off value") [valueNumber v | v <- settingValues s, valueState v == "off"]

onValue :: Setting -> Int
onValue s = firstOf (settingName s ++ " on value") (onValues s)

firstOf :: String -> [a] -> a
firstOf _ (x : _) = x
firstOf what [] = error ("no " ++ what)

onValues :: Setting -> [Int]
onValues s = [valueNumber v | v <- settingValues s, valueState v == "on"]

-- | Captures for a selector word and the values the active and the other image hold; the other
-- bits of each byte are set, so a decoder that does not mask its field fails.
synthetic :: Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
synthetic table selector active activeValue otherValue =
  syntheticWith (0, 0, 0) table selector active activeValue otherValue

-- | As `synthetic`, with the three auto-power-off override cells (fault log as on v3: disabled).
syntheticWith :: (Word32, Word32, Word32) -> Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
syntheticWith override = syntheticFull override (0x41acd800, 0x05000000, 0) [1, 1, 1, 1] 0

syntheticLensQueue :: [Word32] -> [Word32] -> Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
syntheticLensQueue states queue table selector active activeValue otherValue =
  let Pass windows = syntheticFull (0, 3, 0) (0x41acd800, 0x05000000, 0) states 0 table selector active activeValue otherValue
      (prefix, transferAndPending) = splitAt 11 windows
      queueBytes = B.pack [fromIntegral (word `shiftR` s) | word <- queue, s <- [0, 8, 16, 24]]
  in Pass (prefix ++ queueBytes : drop 1 transferAndPending)

-- | As `syntheticWith`, with the fault log cells (base pointer, bytes 0x264..0x267, latch), lens
-- communication's state words (its message header 0x6200_7228 and an empty transfer queue) and the
-- pending startup mode.
syntheticFull :: (Word32, Word32, Word32) -> (Word32, Word32, Word32) -> [Word32] -> Word32 -> Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
syntheticFull (input, mode, skip) (base, bytes, latch) states pending table selector active activeValue otherValue =
  Pass ([le 4 selector, image 0, image 1, le 4 input, le 4 mode, le 1 skip, le 4 base, le 4 bytes, le 4 latch]
    ++ [B.concat (map (le 4) states), le 4 (0x62037228 :: Word32), B.concat (map (le 4) [0, 0, 0 :: Word32]), le 4 pending])
  where
    le n value = B.pack [fromIntegral (value `shiftR` (8 * i)) | i <- [0 .. n - 1]]
    low = minimum (map settingByte (tableSettings table))
    image n = B.pack [byteAt (if n == active then activeValue else otherValue) offset | offset <- [low .. low + 0x40]]
    byteAt value offset = foldl (place value) 0xff [s | s <- tableSettings table, settingByte s == offset]
    place value b s =
      let mask = ((1 `shiftL` settingWidth s) - 1) `shiftL` settingShift s :: Int
      in fromIntegral ((fromIntegral (b :: Word8) .&. (0xff - mask)) .|. ((value s `shiftL` settingShift s) .&. mask))
