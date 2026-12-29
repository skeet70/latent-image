{-# LANGUAGE OverloadedStrings #-}

-- | ConditionsTests TABLE PLAN CHECKER: read-ram captures shaped like body B's 2026-12-13 stock sessions, through the
-- decoder and the binary, and the committed plan against the table.
module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.Aeson as Aeson
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (isInfixOf, isPrefixOf)
import qualified Data.Map.Strict as M
import Data.Maybe (isNothing)
import Data.Word (Word32, Word8)
import Replacement.SessionConditions
import System.Directory (createDirectoryIfMissing, getTemporaryDirectory, removePathForcibly)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.Process (readProcessWithExitCode)
import System.FilePath ((</>))
import System.Posix.Process (getProcessID)

type Captures = M.Map Word32 B.ByteString

main :: IO ()
main = do
  [tablePath, planPath, binary] <- getArgs
  table <- readTable tablePath
  failures <- newIORef (0 :: Int)
  let check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      settings = tableSettings table
      decode = decodePass table . Pass
      baseline = recorded table 0 1 offValue offValue
      with address value = M.insert address value baseline
      refused = refusals . decode

  committed <- Aeson.decodeStrict <$> B.readFile planPath
  check "committed plan equals the table's plan" (committed == (Aeson.decode (planJson table) :: Maybe Aeson.Value))
  let windows = planWindows table
  check "plan: the windows and lengths of the 2026-12-13 sessions" ([(windowAddress w, windowLength w) | w <- windows] ==
    [ (0x00951564, 4), (0x0096ccc3, 0x41), (0x0096ce85, 0x41), (0x00956b8c, 4), (0x009500ec, 4), (0x0096b465, 1), (0x0096ca50, 4)
    , (0x41acda64, 4), (0x4167780c, 4), (0x00973760, 16), (0x0091a548, 4), (0x009738b8, 12), (0x009500f8, 4) ])
  check "plan: every window fits one read-ram request" (all ((<= 248) . windowLength) windows)

  check "the recorded captures have no refusal" (null (refused baseline))

  forM_ [((1, 3, 0), True), ((1, 3, 1), False), ((0, 3, 0), False), ((1, 2, 0), False), ((1, 3, 2), True)] $ \(cells, armed) ->
    check ("override " ++ show cells ++ (if armed then " armed" else " disarmed")) (overrideArmed cells == armed)

  -- Item 0x266 under both latch states: the opened paths, the unnamed bits, and the verdict.
  forM_ [ (0x00, [], 0x00), (0x01, [FaultAndErrorEvent], 0x00), (0x04, [SwitchOff], 0x00), (0x08, [KeyCombination], 0x00)
        , (0x02, [], 0x02), (0x80, [], 0x80), (0xff, [FaultAndErrorEvent, SwitchOff, KeyCombination], 0xf2) ] $ \(byte, paths, unnamed) ->
    forM_ [0, 1] $ \latch -> do
      let outcome = decode (M.insert 0x4167780c (le32 latch) (with 0x41acda64 (itemDump byte)))
          label = "item 0x266 = " ++ show byte ++ ", latch " ++ show latch ++ ": "
      check (label ++ "paths and unnamed bits")
        (fmap (\item -> (operationLogOpens item, operationLogUnnamedBits item)) (outcomeOperationLog outcome) == Right (paths, unnamed))
      check (label ++ "met only at 0") (refusals outcome == [RefusedOperationLog | byte /= 0])

  -- Selector 0 and 7 select image 1, 3 selects image 0.
  forM_ [(0, 1), (3, 0), (7, 1)] $ \(selector, active) -> do
    let label = "selector " ++ show selector ++ ": "
        run a o = decode (recorded table selector active a o)
        allOff = run offValue onValue
    check (label ++ "image " ++ show active ++ " chosen") (fmap profileImage (outcomeProfile allOff) == Just active)
    check (label ++ "all off in the active image is met, whatever the other image holds") (null (refusals allOff))
    forM_ settings $ \s -> forM_ (onValues s) $ \on ->
      check (label ++ settingName s ++ " = " ++ show on ++ " refuses that setting alone")
        (refusals (run (\t -> if settingId t == settingId s then on else offValue t) offValue) == [RefusedSetting s])

  let autoPowerOff = firstOf "AUTO POWER OFF row" [s | s <- settings, settingId s == 0x36]
      outside = recorded table 0 1 (\t -> if settingId t == 0x36 then 3 else offValue t) offValue
  check "AUTO POWER OFF value 3 is outside the mapping and refused" (refused outside == [RefusedSetting autoPowerOff])
  check "AUTO POWER OFF reads bits 5..6 of byte 0x73" (settingByte autoPowerOff == 0x73 && settingShift autoPowerOff == 5 && settingWidth autoPowerOff == 2)

  let onePending = table {tableSettings = [s {settingConfirmed = settingId s /= 0xd1} | s <- settings]}
  check "the committed table has every row confirmed" (all settingConfirmed settings)
  check "a pending mapping is refused" ([settingId s | RefusedSetting s <- refusals (decodePass onePending (Pass baseline))] == [0xd1])

  -- Each condition broken alone, in the second of two passes, through the binary.
  tmp <- getTemporaryDirectory
  pid <- getProcessID
  let root = tmp </> ("session-conditions-tests-" ++ show pid)
      runCheck = readProcessWithExitCode binary ["check", tablePath, root] ""
      refusedLines out = [l | l <- lines out, "  REFUSED: " `isPrefixOf` l]
      session second = do
        removePathForcibly root
        forM_ [(0, baseline), (1, second)] $ \(n, captures) -> writePass root n captures
        runCheck
      breaks =
        [ ("setting " ++ settingName s, recorded table 0 1 (\t -> if settingId t == settingId s then onValue s else offValue t) offValue
          , RefusedSetting s, settingName s) | s <- settings ]
          ++ [ ("operation log item " ++ named, with 0x41acda64 (itemDump byte), RefusedOperationLog, named)
             | (byte, named) <- [(0x01, "0x01, required 0x00; opens fatal exception and internal-error event"), (0x04, "0x04, required 0x00; opens orderly switch-off")
                                , (0x08, "0x08, required 0x00; opens S1 with DISP/BACK and UP held"), (0x10, "unnamed bits 0x10")] ]
          ++ [ ("configuration base", with 0x0096ca50 (le32 0x41ace000), RefusedOperationLog, "configuration base is 0x41ace000") ]
          ++ [ ("lens " ++ show (states, queue), M.insert 0x009738b8 (words32 queue) (with 0x00973760 (words32 states)), RefusedLens, "lens communication")
             | (states, queue) <- [ ([2, 1, 1, 0], [0, 0, 0]), ([0, 1, 1, 0], [0, 0, 0]), ([1, 2, 1, 0], [0, 0, 0]), ([1, 1, 2, 0], [0, 0, 0])
                                  , ([1, 1, 1, 2], [0, 0, 0]), ([1, 1, 1, 0], [1, 0, 0]), ([1, 1, 1, 0], [0, 1, 0]), ([1, 1, 1, 0], [0, 0, 1]) ] ]
          ++ [ ("update screen at " ++ show address, with address (le32 8), RefusedUpdateScreen, "STOP NOW") | address <- [0x009500ec, 0x009500f8] ]
  (code, out, _) <- session baseline
  check "check exits 0 on the recorded captures" (code == ExitSuccess && null (refusedLines out) && any ("session conditions: MET" `isPrefixOf`) (lines out))
  check "check prints how the stock boot must end" (bootEndReminder `elem` lines out)
  forM_ breaks $ \(name, captures, refusal, text) -> do
    check (name ++ " is the only refusal") (refused captures == [refusal])
    (brokenCode, brokenOut, _) <- session captures
    check (name ++ ": check exits 1 and names it alone") (brokenCode == ExitFailure 1 && case refusedLines brokenOut of
      [line] -> text `isInfixOf` line
      _ -> False)
    check (name ++ ": the ending advice gives way only to STOP NOW") ((bootEndReminder `elem` lines brokenOut) == (refusal /= RefusedUpdateScreen))

  -- Each window missing, then short.
  forM_ windows $ \w -> do
    let address = windowAddress w
        short = B.take (windowLength w - 1) (baseline M.! address)
    forM_ [("missing", M.delete address baseline, ReadMissing), ("short", with address short, ReadLength (windowLength w - 1))] $ \(what, captures, fault) -> do
      let label = what ++ " " ++ captureName 1 address
      check (label ++ " is the only refusal") (refused captures == [RefusedRead w fault])
      (faultCode, faultOut, _) <- session captures
      check (label ++ ": check exits 1 and names it") (faultCode == ExitFailure 1 && case refusedLines faultOut of
        [line] -> windowPurpose w `isInfixOf` line
        _ -> False)
  check "a value from an incomplete read is absent" (isNothing (outcomeLens (decode (M.delete 0x009738b8 baseline))))

  -- Refusals of several kinds in one pass are all named.
  let several = M.delete 0x0091a548 (M.insert 0x009500f8 (le32 8) (M.insert 0x00973760 (words32 [2, 1, 1, 0]) (with 0x41acda64 (itemDump 4))))
  (severalCode, severalOut, _) <- session several
  check "every refusal of one pass is named" (severalCode == ExitFailure 1 && length (refusedLines severalOut) == 4)

  -- The override warns without refusing.
  (armedCode, armedOut, _) <- session (with 0x00956b8c (le32 1))
  check "an armed override warns and leaves the exit status at 0" (armedCode == ExitSuccess && any (isInfixOf "30 s auto power-off override armed") (lines armedOut))
  removePathForcibly root

  count <- readIORef failures
  if count == 0 then putStrLn "session-conditions tests: ok" else exitFailure
  where
    writePass root n captures = do
      createDirectoryIfMissing True (root </> "ram")
      forM_ (M.toList captures) $ \(address, payload) -> B.writeFile (root </> captureName n address) payload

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

le32 :: Word32 -> B.ByteString
le32 value = B.pack [fromIntegral (value `shiftR` s) | s <- [0, 8, 16, 24]]

words32 :: [Word32] -> B.ByteString
words32 = B.concat . map le32

-- | The dump 0x264..0x267 holding item 0x266, with the other three bytes set.
itemDump :: Word8 -> B.ByteString
itemDump byte = B.pack [0xff, 0xff, byte, 0xff]

-- | The words body B's 2026-12-13 stock sessions recorded, with profile images built from the table for a selector
-- word and the values the active and the other image hold. The other bits of each profile byte are set.
recorded :: Table -> Word32 -> Int -> (Setting -> Int) -> (Setting -> Int) -> Captures
recorded table selector active activeValue otherValue = M.fromList
  [ (0x00951564, le32 selector), (0x0096ccc3, image 0), (0x0096ce85, image 1)
  , (0x00956b8c, le32 0), (0x009500ec, le32 3), (0x0096b465, B.pack [0])
  , (0x0096ca50, le32 0x41acd800), (0x41acda64, B.pack [0, 0, 0, 5]), (0x4167780c, le32 0)
  , (0x00973760, words32 [1, 1, 1, 0]), (0x0091a548, le32 0x6201722c), (0x009738b8, words32 [0, 0, 0]), (0x009500f8, le32 0) ]
  where
    low = minimum (map settingByte (tableSettings table))
    image n = B.pack [byteAt (if n == active then activeValue else otherValue) offset | offset <- [low .. low + 0x40]]
    byteAt value offset = foldl (place value) 0xff [s | s <- tableSettings table, settingByte s == offset]
    place value b s =
      let mask = ((1 `shiftL` settingWidth s) - 1) `shiftL` settingShift s :: Int
      in fromIntegral ((fromIntegral (b :: Word8) .&. (0xff - mask)) .|. ((value s `shiftL` settingShift s) .&. mask))
