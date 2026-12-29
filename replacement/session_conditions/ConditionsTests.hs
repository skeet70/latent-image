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
  check "plan: selector word, one window per image, the three override cells, the three operation-log cells"
    (map windowLength windows == [4, 0x41, 0x41, 4, 4, 1, 4, 4, 4])
  check "plan: override and operation-log cells" (map windowAddress (drop 3 windows) == [0x00956b8c, 0x009500ec, 0x0096b465, 0x0096ca50, 0x41acda64, 0x4167780c])
  -- Item 0x266 under both latch states: the opened paths, the unnamed bits, and the verdict.
  forM_ [ (0x00, [], 0x00), (0x01, [FaultAndErrorEvent], 0x00), (0x04, [SwitchOff], 0x00), (0x08, [KeyCombination], 0x00)
        , (0x02, [], 0x02), (0x80, [], 0x80), (0xff, [FaultAndErrorEvent, SwitchOff, KeyCombination], 0xf2) ] $ \(byte, paths, unnamed) ->
    forM_ [0, 1] $ \latch -> do
      let outcome = decodePass confirmed (syntheticFull (0, 0, 0) (0x41acd800, itemDump byte, latch) confirmed 0 1 offValue onValue)
          label = "item 0x266 = " ++ show byte ++ ", latch " ++ show latch ++ ": "
      check (label ++ "paths and unnamed bits")
        (fmap (\item -> (operationLogOpens item, operationLogUnnamedBits item)) (outcomeOperationLog outcome) == Right (paths, unnamed))
      check (label ++ "met only at 0") (passMet outcome == (byte == 0))
  let Pass complete = synthetic confirmed 0 1 offValue onValue
      withDump dump = decodePass confirmed (Pass (take 7 complete ++ [dump] ++ drop 8 complete))
      movedBase = decodePass confirmed (syntheticFull (0, 0, 0) (0x41ace000, itemDump 0, 0) confirmed 0 1 offValue onValue)
      noLog = decodePass confirmed (Pass (take 6 complete))
  forM_ [0, 2, 3, 5] $ \count -> do
    let outcome = withDump (B.replicate count 0)
    check ("a dump of " ++ show count ++ " bytes is refused") (outcomeOperationLog outcome == Left (ReadLength 0x41acda64 count) && not (passMet outcome))
  check "a moved configuration base is refused" (outcomeOperationLog movedBase == Left (BaseMoved 0x41ace000) && not (passMet movedBase))
  check "an absent operation-log read is refused" (outcomeOperationLog noLog == Left ReadMissing && not (passMet noLog))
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
  check "check prints the operation log as closed" (any (isInfixOf "operation log: closed, item 0x266 = 0x00") (lines out))
  -- One refused pass of two refuses the session, and the refusal names the byte and what it opens.
  forM_ [ (0x01, "item 0x266 = 0x01", "fatal exception and internal-error event"), (0x04, "item 0x266 = 0x04", "orderly switch-off")
        , (0x08, "item 0x266 = 0x08", "S1 with DISP/BACK and UP held"), (0x10, "item 0x266 = 0x10", "unnamed bits 0x10") ] $ \(byte, named, opens) -> do
    writePass root 1 (syntheticFull (0, 0, 0) (0x41acd800, itemDump byte, 0) confirmed 0 1 offValue onValue)
    (refusedCode, refusedOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
    check ("check refuses " ++ named) (refusedCode == ExitFailure 1 && any (\l -> named `isInfixOf` l && opens `isInfixOf` l) (lines refusedOut))
  let dumpPath = root </> captureName 1 0x41acda64
  forM_ [("short", B.writeFile dumpPath (B.replicate 3 0)), ("missing", removePathForcibly dumpPath)
        , ("misplaced", B.writeFile (root </> captureName 1 0x41acde64) (B.replicate 4 0))] $ \(what, damage) -> do
    damage
    (damagedCode, damagedOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
    check ("check stops on a " ++ what ++ " 0x41acda64 capture") (damagedCode /= ExitSuccess && not (any (isInfixOf "conditions: MET") (lines damagedOut)))
  forM_ [0, 1] $ \n -> writePass root n (syntheticWith (1, 3, 0) confirmed 0 1 offValue onValue)
  (armedCode, armedOut, _) <- readProcessWithExitCode binary ["check", tablePath, root] ""
  check "an armed override warns and leaves the exit status at 0" (armedCode == ExitSuccess && any (isInfixOf "30 s auto power-off override armed") (lines armedOut))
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
    planWindows' _ = [0x00951564, 0x0096ccc3, 0x0096ce85, 0x00956b8c, 0x009500ec, 0x0096b465, 0x0096ca50, 0x41acda64, 0x4167780c]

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

-- | The dump 0x264..0x267 holding item 0x266, with the other three bytes set.
itemDump :: Word32 -> Word32
itemDump byte = 0xff00ffff .|. byte `shiftL` 16

-- | As `synthetic`, with the three auto-power-off override cells (item 0x266 as body B read it).
syntheticWith :: (Word32, Word32, Word32) -> Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
syntheticWith override = syntheticFull override (0x41acd800, 0x05000000, 0)

-- | As `syntheticWith`, with the operation-log cells (base pointer, bytes 0x264..0x267, latch).
syntheticFull :: (Word32, Word32, Word32) -> (Word32, Word32, Word32) -> Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Pass
syntheticFull (input, mode, skip) (base, bytes, latch) table selector active activeValue otherValue =
  Pass [le 4 selector, image 0, image 1, le 4 input, le 4 mode, le 1 skip, le 4 base, le 4 bytes, le 4 latch]
  where
    le n value = B.pack [fromIntegral (value `shiftR` (8 * i)) | i <- [0 .. n - 1]]
    low = minimum (map settingByte (tableSettings table))
    image n = B.pack [byteAt (if n == active then activeValue else otherValue) offset | offset <- [low .. low + 0x40]]
    byteAt value offset = foldl (place value) 0xff [s | s <- tableSettings table, settingByte s == offset]
    place value b s =
      let mask = ((1 `shiftL` settingWidth s) - 1) `shiftL` settingShift s :: Int
      in fromIntegral ((fromIntegral (b :: Word8) .&. (0xff - mask)) .|. ((value s `shiftL` settingShift s) .&. mask))
