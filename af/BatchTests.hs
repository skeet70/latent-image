{-# LANGUAGE OverloadedStrings, ScopedTypeVariables #-}
-- Behavioural tests for //af:af-batch. Every check runs the built binary on a
-- spec written under TEST_TMPDIR and reads its JSON Lines output.
module Main (main) where

import Control.Exception (bracket_)
import Control.Monad (forM, forM_)
import Data.Aeson (Value)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.List (nub, sort)
import FujiAF.Host
import FujiAF.JSON (decodeStrict, encodeCanonical)
import System.Directory (canonicalizePath, doesFileExist)
import System.Environment (getArgs, lookupEnv, setEnv, unsetEnv)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))
import System.Process (readProcessWithExitCode)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    [harness, decision, singlePeak, twoDepths, stub] -> do
      base <- maybe (failH "TEST_TMPDIR is required") pure =<< lookupEnv "TEST_TMPDIR"
      first <- canonicalizePath singlePeak
      second <- canonicalizePath twoDepths
      withTemporaryAt base "af-batch-tests" $ \root ->
        runChecks root harness decision first second stub
    _ -> failH "expected harness, decision, two curves and a stub"

runChecks :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
runChecks root harness decision singlePeak twoDepths stub = do
  determinismAndCoverage root harness decision singlePeak twoDepths
  travelStop root harness decision singlePeak
  boundsStop root harness decision singlePeak
  uncertainStop root harness singlePeak stub
  refusals root harness decision singlePeak
  putStrLn "PASS: bounded batch determinism, coverage, typed stops and spec refusals"

-- Fixtures ------------------------------------------------------------------

sceneValue :: String -> FilePath -> Value
sceneValue name path = obj [("id", s name), ("curve", s path)]

generousLimits :: Value
generousLimits = obj
  [ ("min_position", n 0)
  , ("max_position", n 1000)
  , ("max_attempt_travel", n 100000)
  , ("max_attempt_observations", n 64)
  , ("max_attempt_frames", n 256)
  , ("max_session_attempts", n 64)
  , ("max_session_travel", n 1000000)
  ]

baseSpec :: FilePath -> Integer -> Value
baseSpec curve seedValue = obj
  [ ("schema", s "af-batch-v1")
  , ("origin", s "synthetic")
  , ("session", s "batch-test")
  , ("seed", n seedValue)
  , ("scenes", arr [sceneValue "scene-one" curve])
  , ("pair", obj [("baseline", s "A1"), ("candidate", s "A2")])
  , ("starts", obj [("count", n 1), ("margin_units", n 100)])
  , ("stage_offset_units", n 10)
  , ("directions", arr [s "from-low"])
  , ("repeats", n 1)
  , ("limits", generousLimits)
  ]

coverageSpec :: FilePath -> FilePath -> Integer -> Value
coverageSpec first second seedValue =
  set "scenes" (arr [sceneValue "scene-one" first, sceneValue "scene-two" second]) $
  set "starts" (obj [("count", n 2), ("margin_units", n 100)]) $
  set "directions" (arr [s "from-low", s "from-high"]) $
  set "repeats" (n 2) $
  baseSpec first seedValue

-- Harness -------------------------------------------------------------------

writeSpec :: FilePath -> Value -> IO ()
writeSpec path value = B.writeFile path (encodeCanonical value)

runBatch :: FilePath -> FilePath -> FilePath -> FilePath -> IO (ExitCode, String, String)
runBatch harness decision spec output =
  readProcessWithExitCode harness [decision, "--spec", spec, "--output", output] ""

runOK :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
runOK harness decision spec output = do
  (status, _, errors) <- runBatch harness decision spec output
  ensure (status == ExitSuccess) ("batch failed: " ++ errors)

runAndRead :: FilePath -> FilePath -> FilePath -> FilePath -> IO [Value]
runAndRead harness decision spec output = do
  runOK harness decision spec output
  decodeLines output

decodeLines :: FilePath -> IO [Value]
decodeLines path = do
  bytes <- B.readFile path
  forM (filter (not . B.null) (BC.lines bytes)) $ \line -> either failH pure (decodeStrict line)

attemptsOf :: [Value] -> [Value]
attemptsOf values = filter (\value -> str (get value "record") == "attempt") values

footerOf :: [Value] -> IO Value
footerOf values = case reverse values of
  value : _ -> pure value
  [] -> failH "missing batch footer"

splitFooter :: [Value] -> IO ([Value], Value)
splitFooter values = case reverse values of
  footer : rest -> pure (reverse rest, footer)
  [] -> failH "empty batch output"

outcomeOf :: Value -> String
outcomeOf value = str (get value "outcome")

assertStop :: [Value] -> Value -> String -> String -> Maybe String -> IO ()
assertStop attempts footer outcome stopReason expectedReason = do
  case attempts of
    first : rest -> do
      ensure (outcomeOf first == outcome) ("first attempt outcome, expected " ++ outcome)
      case expectedReason of
        Just reason -> ensure (str (get first "reason") == reason) ("first attempt reason, expected " ++ reason)
        Nothing -> pure ()
      forM_ rest $ \attempt -> ensure (outcomeOf attempt == "not-run") "a later attempt ran after a stop"
      ensure (num (get (get footer "counts") "not-run") == fromIntegral (length rest)) "footer not-run count"
    [] -> failH "no attempt records"
  ensure (str (get footer "stop_reason") == stopReason) ("footer stop reason, expected " ++ stopReason)

-- Checks --------------------------------------------------------------------

determinismAndCoverage :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
determinismAndCoverage root harness decision first second = do
  let spec = root </> "coverage.json"
      firstOutput = root </> "coverage-1.jsonl"
      secondOutput = root </> "coverage-2.jsonl"
  writeSpec spec (coverageSpec first second 7)
  runOK harness decision spec firstOutput
  runOK harness decision spec secondOutput
  firstBytes <- B.readFile firstOutput
  secondBytes <- B.readFile secondOutput
  ensure (firstBytes == secondBytes) "two runs of one spec are not byte-identical"
  values <- decodeLines firstOutput
  (body, footer) <- splitFooter values
  case body of
    header : _ -> do
      ensure (str (get header "schema") == "af-batch-run-v1") "unexpected header schema"
      ensure (str (get header "origin") == "synthetic") "unexpected header origin"
      ensure (num (get header "planned_attempts") == 32) "unexpected planned attempt count"
    [] -> failH "missing batch header"
  ensure (str (get footer "stop_reason") == "complete") "coverage batch did not complete"
  let attempts = attemptsOf values
      expected = sort
        [ (sceneName, startIndex, direction, repeatIndex, policy)
        | sceneName <- ["scene-one", "scene-two"]
        , startIndex <- [0, 1]
        , direction <- ["from-low", "from-high"]
        , repeatIndex <- [0, 1]
        , policy <- ["A1", "A2"]
        ]
      observed = sort
        [ ( str (get attempt "scene")
          , num (get attempt "start_index")
          , str (get attempt "direction")
          , num (get attempt "repeat")
          , str (get attempt "policy")
          )
        | attempt <- attempts
        ]
  ensure (length attempts == 32) "coverage batch attempt count"
  ensure (observed == expected) "coverage is not one baseline and one candidate per scene/start/direction/repeat"
  forM_ ["A1", "A2"] $ \policy -> do
    let slots = [num (get attempt "order_slot") | attempt <- attempts, str (get attempt "policy") == policy]
    ensure (1 `elem` slots && 2 `elem` slots) ("both order slots do not occur for " ++ policy)
  forM_ ["scene-one", "scene-two"] $ \sceneName -> do
    let positions = sort . nub $ [num (get attempt "start_position") | attempt <- attempts, str (get attempt "scene") == sceneName]
    ensure (positions == [100, 900]) ("unexpected start positions for " ++ sceneName)
    forM_ positions $ \position -> ensure (position > 0 && position < 1000) "start position is not strictly interior"
  let directions = nub [str (get attempt "direction") | attempt <- attempts]
  ensure (sort directions == ["from-high", "from-low"]) "requested directions are not both present"
  let otherSpec = root </> "coverage-other-seed.json"
      otherOutput = root </> "coverage-other-seed.jsonl"
  writeSpec otherSpec (coverageSpec first second 8)
  otherValues <- runAndRead harness decision otherSpec otherOutput
  let order = map (\attempt -> str (get attempt "attempt_id")) attempts
      otherOrder = map (\attempt -> str (get attempt "attempt_id")) (attemptsOf otherValues)
  ensure (length order == length otherOrder) "a different seed changed the planned attempt count"
  ensure (order /= otherOrder) "a different seed did not change the execution order"

travelStop :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
travelStop root harness decision curve = do
  let spec = root </> "tiny-travel.json"
      output = root </> "tiny-travel.jsonl"
      limits = set "max_attempt_travel" (n 5) generousLimits
  writeSpec spec (set "limits" limits (baseSpec curve 11))
  values <- runAndRead harness decision spec output
  footer <- footerOf values
  assertStop (attemptsOf values) footer "refused" "attempt-travel-limit" (Just "attempt-travel-limit")

boundsStop :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
boundsStop root harness decision curve = do
  let spec = root </> "out-of-bounds.json"
      output = root </> "out-of-bounds.jsonl"
      limits = set "max_position" (n 600) generousLimits
  writeSpec spec (set "limits" limits (baseSpec curve 12))
  values <- runAndRead harness decision spec output
  footer <- footerOf values
  assertStop (attemptsOf values) footer "refused" "position-out-of-bounds" (Just "position-out-of-bounds")

uncertainStop :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
uncertainStop root harness curve stub = do
  let spec = root </> "uncertain.json"
      output = root </> "uncertain.jsonl"
      logPath = root </> "stub.log"
  writeSpec spec (baseSpec curve 13)
  writeFile logPath ""
  bracket_ (setEnv "AF_BATCH_STUB_LOG" logPath) (unsetEnv "AF_BATCH_STUB_LOG") $ do
    values <- runAndRead harness stub spec output
    footer <- footerOf values
    assertStop (attemptsOf values) footer "uncertain-reply" "uncertain-reply" Nothing
  starts <- length . lines <$> readFile logPath
  ensure (starts == 1) "the decision adapter was started more than once"

refusals :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
refusals root harness decision curve = do
  let base = baseSpec curve 14
  rejectSpec root harness decision "unknown-field" (set "extra" (n 1) base)
  rejectSpec root harness decision "wrong-origin" (set "origin" (s "hardware") base)
  rejectSpec root harness decision "staging-outside" (set "stage_offset_units" (n 600) base)
  rejectSpec root harness decision "out-of-range" (set "repeats" (n 0) base)

rejectSpec :: FilePath -> FilePath -> FilePath -> String -> Value -> IO ()
rejectSpec root harness decision name value = do
  let spec = root </> (name ++ ".json")
      output = root </> (name ++ ".jsonl")
  writeSpec spec value
  (status, _, _) <- runBatch harness decision spec output
  ensure (status /= ExitSuccess) (name ++ " spec was accepted")
  exists <- doesFileExist output
  ensure (not exists) (name ++ " refusal wrote an output file")
