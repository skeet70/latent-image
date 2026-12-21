-- | witness-decode-tests SCENARIOS: runs the encoder's host scenarios and decodes their 30 frame-per-second samples
-- and store logs, plain and slowed, jittered and cut, requiring the encoder's own words back.
module Main (main) where

import Control.Monad (unless)
import Data.List (isPrefixOf)
import Data.Word (Word32)
import Numeric (readHex)
import Replacement.Witness.Decode
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)
import System.Process (callProcess)
import qualified Data.ByteString.Char8 as C

-- | Scenarios whose half-bit (10 ticks, 100 ms) a 30 frame-per-second video resolves; `c1-cut` runs at 5 ticks.
videoScenarios, storeScenarios :: [String]
videoScenarios = ["healthy", "panic-held-lock", "fatal-svc", "data-abort", "nested-fault", "core1-fault", "core1-record-only", "tick-stopped"]
storeScenarios = videoScenarios ++ ["c1-cut"]

data Scenario = Scenario {samples :: [Sample], stores :: [(Double, Word32)], expected :: [[Word32]], calibration :: [Int]}

main :: IO ()
main = do
  args <- getArgs
  binary <- case args of
    [path] -> pure path
    _ -> die "usage: witness-decode-tests SCENARIOS"
  base <- maybe "." id <$> lookupEnv "TEST_TMPDIR"
  let dir = base </> "witness-scenarios"
  createDirectoryIfMissing True dir
  callProcess binary [dir]
  failures <- concat <$> mapM (\name -> checks name <$> load dir name) storeScenarios
  mapM_ (hPutStrLn stderr) failures
  unless (null failures) exitFailure
  putStrLn ("decoded " ++ show (length storeScenarios) ++ " scenarios")

load :: FilePath -> String -> IO Scenario
load dir name = do
  ss <- either die pure . parseSamples =<< readFile (dir </> name ++ ".samples")
  st <- readStores (dir </> name ++ ".stores.jsonl")
  fs <- map (map hexWord . words) . lines <$> readFile (dir </> name ++ ".frames")
  cal <- map read . words <$> readFile (dir </> name ++ ".calibration")
  pure (Scenario ss st fs cal)
  where hexWord w = case readHex w of [(v, "")] -> v; _ -> error ("bad hex " ++ w)

readStores :: FilePath -> IO [(Double, Word32)]
readStores path = map row . filter (not . C.null) . C.lines <$> C.readFile path
  where
    row line =
      let text = C.unpack line
          value = takeWhile (/= '"') (drop (length key) (snd (breakOn key text)))
          tick = takeWhile (/= ',') (drop 1 (dropWhile (/= ',') (drop 1 (dropWhile (/= ',') (drop 1 (dropWhile (/= '[') text))))))
       in (read tick / 12.0e6, case readHex value of [(v, "")] -> v; _ -> error ("bad value " ++ text))
    key = "\"value\":\"0x"
    breakOn k s = case s of
      [] -> ([], [])
      _ | k `isPrefixOf` s -> ([], s)
      c : more -> let (a, b) = breakOn k more in (c : a, b)

values :: Frame -> [Word32]
values = map decodedValue . frameWords

-- | Every word of a stream or fault frame decoded with parity, and each such frame a prefix of an encoder frame. W0's
-- frames are checked by `calibrationOf`.
noFalseWords :: [[Word32]] -> [Frame] -> Bool
noFalseWords encoded decoded =
  all (\f -> all decodedParity (frameWords f) && any (values f `isPrefixOf`) encoded) [f | f <- decoded, frameKind f /= Calibration]

-- | Every encoder frame decoded whole, or, for the last, at least its words before the one in flight.
allFrames :: [[Word32]] -> [Frame] -> Bool
allFrames encoded decoded = and (zipWith found [1 :: Int ..] encoded)
  where
    found index e = any (\f -> values f `isPrefixOf` e && length (values f) >= length e - (if index == length encoded then 1 else 0)) decoded

-- | The lamp as a 30 frame-per-second camera with jittered frame timestamps sees it: frame k at
-- t0 + k/30 + 8 ms * sin(2.3 k), each holding the level the store log gives at that time.
jitteredVideo :: [(Double, Word32)] -> [Sample]
jitteredVideo stores = case (stores, reverse stores) of
  ((t0, _) : _, (t1, _) : _) ->
    let levels = samplesOfStores stores
        at t = foldl (\lit s -> if sampleTime s <= t then sampleLit s else lit) False (takeWhile ((<= t) . sampleTime) levels)
        times = takeWhile (< t1 + 2) [t0 + fromIntegral k / 30 + 0.008 * sin (2.3 * fromIntegral k) | k <- [0 :: Int ..]]
     in [Sample t (at t) | t <- times]
  _ -> []

-- | Stretched by 8 % with a deterministic jitter of up to 3 % of the half-bit on each store.
warp :: Double -> [(Double, Word32)] -> [(Double, Word32)]
warp unit = zipWith (\i (t, v) -> (1.08 * t + 0.03 * unit * sin (1.7 * fromIntegral i), v)) [0 :: Int ..]

checks :: String -> Scenario -> [String]
checks name s =
  [name ++ ": video frames" | name `elem` videoScenarios, not (allFrames (expected s) video)]
    ++ [name ++ ": video false words" | not (noFalseWords (expected s) video)]
    ++ [name ++ ": store frames" | not (allFrames (expected s) exact)]
    ++ [name ++ ": slowed and jittered store frames" | not (allFrames (expected s) warped && noFalseWords (expected s) warped)]
    ++ [name ++ ": cut store frames" | null cut || not (noFalseWords (expected s) cut)]
    ++ [name ++ ": calibration " ++ show (calibrationOf exact) | not (null (calibration s)), map snd (calibrationOf exact) /= map (const True) (calibration s)]
    ++ [name ++ ": video calibration at 10 ticks " ++ show (calibrationOf video) | not (null (calibration s)), not (any (\(u, ok) -> ok && abs (u - 0.1) < 0.01) (calibrationOf video))]
    ++ [name ++ ": jittered video frames" | name `elem` videoScenarios, not (allFrames (expected s) jittered && noFalseWords (expected s) jittered)]
    ++ [name ++ ": jittered video calibration at 8 ticks " ++ show (calibrationOf jitteredAll) | not (null (calibration s)), not (any (\(u, ok) -> ok && abs (u - 0.08) < 0.008) (calibrationOf jitteredAll))]
    ++ semantic name exact
  where
    -- A 30 frame-per-second video resolves the 100 ms half-bit; W0's faster segments may fail there by design.
    video = [f | f <- framesOf (runsOf (samples s)), frameKind f == Calibration || abs (frameUnit f - 0.1) < 0.015]
    exact = framesOf (storeRuns (stores s))
    jitteredAll = framesOf (runsOf (jitteredVideo (stores s)))
    jittered = [f | f <- jitteredAll, frameKind f == Calibration || abs (frameUnit f - 0.1) < 0.015]
    unit = case exact of f : _ -> frameUnit f; [] -> 0.1
    warped = framesOf (storeRuns (warp unit (stores s)))
    stop = case (stores s, reverse (stores s)) of ((t0, _) : _, (t1, _) : _) -> t0 + 0.6 * (t1 - t0); _ -> 0
    cut = framesOf (storeRuns (takeWhile ((< stop) . fst) (stores s)))

-- | Fault-frame fields read back: tag, core, count and class, saved pc, r0, r1.
semantic :: String -> [Frame] -> [String]
semantic name frames = case name of
  "panic-held-lock" -> expect Fault [0xfa000102, 0x00b20a10, 0x0f, 1]
  "nested-fault" -> expect Nested [0xfb000204, 0x0004cbe0]
  "core1-fault" -> expect Fault [0xfa010103, 0x000da600, 0x0d, 77]
  "core1-record-only" -> expect Fault [0xfa010004, 0x000db000, 0x11, 0x22]
  _ -> []
  where
    expect kind prefix =
      [name ++ ": no " ++ show kind ++ " frame starting " ++ show prefix | not (any (\f -> frameKind f == kind && prefix `isPrefixOf` values f) frames)]
