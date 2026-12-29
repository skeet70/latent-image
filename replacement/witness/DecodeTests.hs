-- | witness-decode-tests SCENARIOS: runs the encoder's host scenarios at 10 ticks a half-bit and decodes their store
-- logs, plain, slowed and jittered, and cut, and their video as a 30 frame-per-second camera with rate offsets,
-- integrating exposures and jittered timestamps records it, requiring the encoder's own words back.
module Main (main) where

import Control.Monad (unless)
import Data.List (isPrefixOf, nub)
import Data.Word (Word32)
import Replacement.Witness.Camera
import Replacement.Witness.Decode
import Replacement.Witness.Scenario
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)
import System.Process (callProcess)

videoScenarios :: [String]
videoScenarios = ["healthy", "panic-held-lock", "fatal-svc", "data-abort", "nested-fault", "core1-fault", "core1-record-only", "tick-stopped", "park-loop"]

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
  refused <- load dir "c1-refusal"
  let failures = panicSites ++ concatMap (uncurry storeChecks) (streamed ++ [("c1-cut", cut), ("c1-refusal", refused)]) ++ concatMap (uncurry videoChecks) streamed
  mapM_ (hPutStrLn stderr) failures
  unless (null failures) exitFailure
  putStrLn ("decoded " ++ show (length streamed + 2) ++ " scenarios")

-- | The forced bank and loader panics of C1T's controls (`bank-svc` at 0xad7220, `thunk` at 0x4972c), and a stack-guard
-- trip, which is neither.
panicSites :: [String]
panicSites =
  [ "panic site of " ++ show (word, pc)
  | (word, pc, want) <-
      [(0x00000a22, 0x00ad7224, Just (BankLoop 0x00ad7220)), (0xfffb8a22, 0x00049738, Just (LoaderThunk 0x0004972c)), (0x000c0a3b, 0x000497c0, Nothing)]
  , panicSite (faultCode word) pc /= want
  ]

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
  "fatal-svc" -> expect Fault (FaultCode 28 2 0 False 0 0) [0x00043610]
  "data-abort" -> expect Fault (FaultCode 28 4 0 False 0 0) [0x00721b10, 0x00721a5c]
  "nested-fault" -> expect Nested (FaultCode 0 4 0 True 0 0) [0x0004cbe0]
  "core1-fault" -> expect Fault (FaultCode 7 3 1 False 0 0) [0x000da600, 0]
  "core1-record-only" -> expect Fault (FaultCode 0 4 1 False 0 0) [0x000db000, 0]
  "tick-stopped" -> [name ++ ": sender" | senders frames /= [(True, True)]]
  "park-loop" -> [name ++ ": sender" | senders frames /= [(False, False)]]
  "c1-refusal" ->
    [ name ++ ": no refused backup write"
    | null [() | f <- frames, w : rest <- [values f], guardRefused w, [summary, caller] <- [drop 15 rest]
        , refusalOf summary caller == Refusal 0x12 4 (Just (17, 0, Just 0x1f, 0x0069d048))]
    ]
  _ -> []
  where
    senders fs = nub [(sentByCore1 w, core0TickStopped w) | f <- fs, frameKind f == Status, w : _ <- [values f]]
    expect kind code rest =
      [ name ++ ": no " ++ show kind ++ " frame " ++ show code ++ " " ++ show rest
      | not (any (\f -> frameKind f == kind && matches code rest (values f)) frames)
      ]
    matches code rest (first : others) = faultCode first == code && rest `isPrefixOf` others
    matches _ _ [] = False
