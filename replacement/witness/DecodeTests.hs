-- | witness-decode-tests SCENARIOS: runs the encoder's host scenarios at 10 ticks a half-bit and decodes their store
-- logs, plain, slowed and jittered, and cut, and their video as a 30 frame-per-second camera with rate offsets,
-- integrating exposures and jittered timestamps records it, requiring the encoder's own words back.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftL, (.&.), (.|.))
import Data.List (isPrefixOf)
import Data.Word (Word32)
import Replacement.Witness.Camera
import Replacement.Witness.Decode
import Replacement.Witness.HelperCheck (checkFields)
import Replacement.Witness.Scenario
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)
import System.Process (callProcess)

videoScenarios :: [String]
videoScenarios = ["healthy", "panic-held-lock", "panic-wide-unit", "fatal-svc", "data-abort", "undefined", "nested-fault", "core1-fault", "core1-record-only", "tick-stopped", "park-loop", "lost-insert", "lost-switch", "guard-refusal", "check-passed", "check-failed", "check-hung-core1", "check-thumb", "wait-core1-abort", "wait-core1-lock", "wait-self", "wait-scheduler"]

half :: Int
half = 10

-- | Offsets of -3, 0 and +3 %, exposures of a whole frame and of 10 ms, 8 ms timestamp jitter.
cameras :: [Camera]
cameras = [Camera 30 offset exposure 0.008 1 seed | (seed, (offset, exposure)) <- zip [1 ..] ((,) <$> [-0.03, 0, 0.03] <*> [1 / 30, 0.01])]

main :: IO ()
main = do
  args <- getArgs
  binary <- case args of
    [path] -> pure path
    _ -> die "usage: witness-decode-tests SCENARIOS"
  base <- maybe "." id <$> lookupEnv "TEST_TMPDIR"
  let dir = base </> "witness-scenarios"
  createDirectoryIfMissing True dir
  callProcess binary [dir, show half]
  streamed <- mapM (\name -> (name,) <$> load (dir </> show half) name) videoScenarios
  cut <- load dir "c1-cut"
  let failures = concatMap (uncurry storeChecks) (streamed ++ [("c1-cut", cut)]) ++ concatMap (uncurry videoChecks) streamed
      -- A start that finds the clock chip without power asks for nine backup writes.
      powerLoss = lookup "backup_requests" (statusFields (replicate 13 0 ++ [0x00800009]))
      failures' = failures ++ savedAddresses ++ otherReadings ++ ["power-loss start: " ++ show powerLoss | powerLoss /= Just "9 of 9"]
  mapM_ (hPutStrLn stderr) failures'
  unless (null failures') exitFailure
  putStrLn ("decoded " ++ show (length streamed + 1) ++ " scenarios")

-- | The saved pc of each vector in both states, and the two software faults.
savedAddresses :: [String]
savedAddresses =
  ["class " ++ show exception ++ " pc " ++ show word ++ " reads " ++ show got | (exception, word, want) <- traps, let got = trappedAt exception word, got /= want]
    ++ ["class " ++ show fault ++ " on core " ++ show core ++ " reads " ++ show got | (fault, core, word, want) <- software, let got = softwareFault (FaultCode 0 fault core False 0 0) word, got /= want]
    ++ ["wait record class " ++ show exception ++ " pc " ++ show word ++ " reads " ++ show got | (exception, word, want) <- waits, let got = lookup "record_pc" (waitFields [0x0004de00, 0, exception, word]), got /= Just want]
  where
    waits = [(2, 0x43614, "0x43610"), (2, 0xb4a013, "0xb4a010 Thumb"), (1, 0xb4a00f, "0xb4a010 Thumb"), (5, 0xb4a011, "0xb4a010 Thumb")]
    traps =
      [ (1, 0x48ee0, (0x48ee0, False)), (1, 0xb4a00f, (0xb4a010, True)), (2, 0x43614, (0x43610, False)), (2, 0xb4a013, (0xb4a010, True))
      , (3, 0xda600, (0xda600, False)), (4, 0xb4a011, (0xb4a010, True)) ]
    software =
      [ (5, 1, 0xb4a011, Just (Core1Thumb 0xb4a010)), (5, 1, 0xb4a010, Just (RootPanic 0xb4a010)), (5, 0, 0xb4a011, Nothing)
        , (7, 1, 0xb4a010, Nothing) ] -- a fast interrupt

-- | The sector-read byte, and the two code words whose low byte is not a task and a unit bit.
otherReadings :: [String]
otherReadings =
  ["sector reads " ++ show word ++ " read " ++ show got | (word, want) <- reads', let got = lookup "sector_reads" (statusFields (replicate 13 0 ++ [word])), got /= Just want]
    ++ ["a wait's tag reads " ++ show got | let got = lookup "tag" (waitFields [0x0004ce92]), got /= Just "0x92"]
    ++ ["panic " ++ show word ++ " reads " ++ show got | (word, want) <- panics, let got = faultCode word, got /= want]
    ++ ["a switch-off frame reads " ++ show got
       | let got = waitFields [0x00074e09, 0x00000802, 0x00001234, 0x12340000]
       , got /= [("site", "switch-off"), ("by", "core 0"), ("armed", "shutter, cleaning"), ("cause", "deadline"), ("faulted_steps", "hold"), ("detail", "0x1234"), ("power_hold", "released")]]
  where
    -- Units 0x3e, 0x41 and 0x5f, and a fault whose bits look like the second page's.
    panics =
      [ (panic 0x3e 205, FaultCode 28 2 0 False 0x3e 205), (panic 0x3f 0x132, FaultCode 28 2 0 False 0x41 200)
      , (panic 0x3f 0x1fff, FaultCode 28 2 0 False 0x5f 1020), (panic 0x3f 0x132 + 0x200, FaultCode 28 4 0 False 0x3f 0x132) ]
    panic unit line = line `shiftL` 19 .|. (unit .&. 0x1f) `shiftL` 14 .|. (unit .&. 0x20) `shiftL` 2 .|. 0xa1c
    reads' = [(0x00000003, "not present, or not entered"), (0x80000003, "none failed"), (0xff000003, "failed: 7 or more though the card was ready, 15 or more because it never became ready")]

-- | Stretched by 8 % with a deterministic jitter of up to 3 % of the half-bit on each store.
warp :: Double -> [(Double, Word32)] -> [(Double, Word32)]
warp unit = zipWith (\i (t, v) -> (1.08 * t + 0.03 * unit * sin (1.7 * fromIntegral i), v)) [0 :: Int ..]

storeChecks :: String -> Scenario -> [String]
storeChecks name s =
  [name ++ ": store frames" | not (allFrames (expected s) exact)]
    ++ [name ++ ": store false words" | not (noFalseWords (expected s) exact)]
    ++ [name ++ ": slowed and jittered store frames" | not (allFrames (expected s) warped && noFalseWords (expected s) warped)]
    ++ [name ++ ": cut store frames" | null cut || not (noFalseWords (expected s) cut)]
    ++ [name ++ ": calibration " ++ show (calibrationOf exact) | not (null (calibration s)), map snd (calibrationOf exact) /= map (const True) (calibration s)]
    ++ [name ++ ": store tick " ++ show (tickOf exact) | not (null (calibration s)), not (near 0.001 modelTick (tickOf exact))]
    ++ semantic name exact
  where
    exact = framesOf (storeRuns (stores s))
    unit = case exact of f : _ -> frameUnit f; [] -> 0.1
    warped = framesOf (storeRuns (warp unit (stores s)))
    stop = case (stores s, reverse (stores s)) of ((t0, _) : _, (t1, _) : _) -> t0 + 0.6 * (t1 - t0); _ -> 0
    cut = framesOf (storeRuns (takeWhile ((< stop) . fst) (stores s)))

-- | Per camera: every encoder frame and no false word; the stream's half-bit length recovered; for W0, the tick
-- recovered and the 8- and 10-tick frames decoded with parity.
videoChecks :: String -> Scenario -> [String]
videoChecks name s = concatMap check cameras
  where
    check camera =
      let frames = decodeVideo defaultReading (record camera (levelsOfStores (stores s)))
          seen = modelTick * (1 + cameraOffset camera)
          tick = tickOf frames
          label = name ++ " " ++ show (cameraOffset camera, cameraExposure camera) ++ ": "
          calibrated = [round (u / seen) :: Int | (u, True) <- calibrationOf frames]
       in [label ++ "video frames" | not (allFrames (expected s) frames)]
            ++ [label ++ "video false words" | not (noFalseWords (expected s) frames)]
            ++ [label ++ "stream unit " ++ show (streamUnit frames) | not (near 0.02 (fromIntegral half * seen) (streamUnit frames))]
            ++ [label ++ "video tick " ++ show tick | not (null (calibration s)), not (near 0.005 seen tick)]
            ++ [label ++ "video calibration " ++ show calibrated | not (null (calibration s)), not (all (`elem` calibrated) [8, 10])]
            ++ semantic label frames

near :: Double -> Double -> Maybe Double -> Bool
near tolerance want = maybe False (\got -> abs (got / want - 1) < tolerance)

-- | Fault frames read back: the code word's fields, the saved pc and the interrupted mode's lr.
semantic :: String -> [Frame] -> [String]
semantic name frames = case takeWhile (/= ' ') name of
  "panic-held-lock" -> expect Fault (FaultCode 28 2 0 False 0x0f 1) [0x00b20a10]
  "panic-wide-unit" -> expect Fault (FaultCode 28 2 0 False 0x2b 5) [0x00b20a10]
  "fatal-svc" -> expect Fault (FaultCode 28 2 0 False 0 0) [0x00043610]
  "data-abort" -> expect Fault (FaultCode 28 4 0 False 0 0) [0x00721b10, 0x00721a5c]
  "undefined" -> expect Fault (FaultCode 28 1 0 False 0 0) [0x00048ee0, 0x006d3118]
  "nested-fault" -> expect Nested (FaultCode 0 4 0 True 0 0) [0x0004cbe0]
  "core1-fault" -> expect Fault (FaultCode 7 3 1 False 0 0) [0x000da600, 0]
  "wait-core1-abort" -> fields Waiting waitFields [("site", "IRQ vector"), ("running", "28"), ("holder", "core 1"), ("tag", "0x12"), ("record_class", "3"), ("record_pc", "0xb28100 Thumb"), ("scheduler_lock_b", "free")]
  "wait-core1-lock" -> fields Waiting waitFields [("holder", "core 1"), ("record_class", "0"), ("record_pc", "0x0"), ("scheduler_lock_b", "core 1"), ("object_lock_b", "free")]
  "wait-core1-vector" -> fields Waiting waitFields [("running", "28"), ("holder", "core 1"), ("core_1_interrupt", "lock claimed, depth 2")]
  "core1-waits-vector" -> fields Waiting waitFields [("site", "core 1's IRQ vector"), ("running_b", "88"), ("tag", "0x11"), ("core_0_exception", "2"), ("core_0_pc", "0xb20a0c")]
  "core0-waits-in-b" -> fields Waiting waitFields [("site", "core 0 in domain B's lock acquire"), ("running", "28"), ("core_1_exception", "4"), ("core_1_pc", "0xb2c100"), ("lock_word", "0x1"), ("waiter", "0xb19224")]
  "core0-fault-then-core1" -> fields Waiting waitFields [("site", "core 0 stopped after its fault"), ("running_b", "88"), ("tag", "0x0"), ("core_0_exception", "4"), ("core_0_pc", "0x721b10")]
  "core1-stopped" -> fields Waiting waitFields [("site", "core 1 stopped"), ("running_b", "88"), ("global_lock", "0x11"), ("core_1_last_pc", "0x69cbf4"), ("core_1_waits_for", "0x400e4580"), ("core_1_waiter", "0xb19224"), ("core_1_last_tick", "5000")]
  "core1-waits-acquire" -> fields Waiting waitFields [("site", "core 1's lock acquire"), ("core_0_exception", "0"), ("lock_word", "0xb210d0"), ("waiter", "0xb19224")]
  "wait-self" -> fields Waiting waitFields [("site", "critical pair"), ("holder", "core 0"), ("tag", "0x21")]
  "wait-scheduler" -> fields Waiting waitFields [("site", "scheduler acquire"), ("holder", "core 0"), ("holder_site", "core 0 at 0xb210d0 in K7b lifecycle"), ("waiter_site", "core 0 at 0xb19224 in K3 semaphores")]
  -- The two lost-work controls, told apart by the task selected and the reschedule word.
  "lost-insert" -> fields Status statusFields [("state_73", "0x1"), ("running_a", "27"), ("selected_a", "27"), ("last_list_change", "insert-lost task 73"), ("last_switch", "save task 73"), ("reschedule_a", "0x0"), ("guard_refused", "no")]
  "lost-switch" -> fields Status statusFields [("state_73", "0x1"), ("running_a", "27"), ("selected_a", "73"), ("last_list_change", "insert-selected task 73"), ("last_switch", "save task 73"), ("reschedule_a", "0x1"), ("guard_refused", "no")]
  "guard-refusal" -> fields Status statusFields [("guard_refused", "yes")]
    ++ [name ++ ": the guard's words" | not (any (\f -> all (`elem` statusFields (values f)) [("guard_refusals", "1"), ("guard_core", "0"), ("guard_caller", "0x69d048"), ("guard_entry", "17"), ("guard_field", "0x2c"), ("backup_requests", "4 of 3"), ("start_status", "0x40"), ("sector_reads", "failed: 2 though the card was ready, 3 because it never became ready")]) frames)]
  "check-failed" -> fields HelperCheck checkFields [("check_core", "0"), ("failed", "loader A compare"), ("differs", "result"), ("failed_helpers", "1"), ("returned", "0x20")]
  "check-hung-core1" -> fields HelperCheck checkFields [("check_core", "1"), ("stopped_in", "loader B uidiv")]
  "check-thumb" -> fields HelperCheck checkFields [("thumb_probe", "wrong result"), ("taken_result", "0x8e0330"), ("not_taken_result", "0x8e0330")]
  "check-passed" -> [name ++ ": a check frame on a boot that passed" | any ((== HelperCheck) . frameKind) frames]
  "core1-record-only" -> expect Fault (FaultCode 0 4 1 False 0 0) [0x000db000, 0]
  _ -> []
  where
    expect kind code rest =
      [ name ++ ": no " ++ show kind ++ " frame " ++ show code ++ " " ++ show rest
      | not (any (\f -> frameKind f == kind && matches code rest (values f)) frames)
      ]
    fields kind decode want =
      [ name ++ ": no " ++ show kind ++ " frame with " ++ show want
      | not (any (\f -> frameKind f == kind && all (`elem` decode (take 10 (values f))) want) frames)
      ]
    matches code rest (first : others) = faultCode first == code && rest `isPrefixOf` others
    matches _ _ [] = False
