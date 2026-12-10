{-# LANGUAGE LambdaCase #-}
module Main (main) where

import Control.Monad (when, (>=>))
import Data.Aeson (eitherDecodeStrict', encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified FujiAF.FirstStage as F
import Replacement.Trace.Compare
import Replacement.Trace.Decode
import Replacement.Trace.Expect
import Replacement.Trace.Plan
import System.Directory (doesFileExist)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), die, exitWith)

usage :: String
usage = unlines
  [ "trace-tool plan SYMBOLS OUT_PLAN_JSON [--scope minimal|full] [--resume-from WINDOW]"
  , "  minimal: only what the booted image cannot tell (no stock tables, log store header only); full (default): all"
  , "trace-tool decode SYMBOLS FUNCTION_RANGES_TSV REPO_ROOT OUT_JSON [--pass N] [--sites SITES_JSON] [--image SD_RAM_IMAGE] [--expected EXPECTED_JSON --stop NAME [--route NAME]] CAPTURE_DIR PLAN_JSON [CAPTURE_DIR PLAN_JSON ...]"
  , "  captures are one boot's attaches (stops) in order; each stop decodes on its own under stops, and each merged window comes from the latest stop holding it"
  , "  --expected: checks the refusal sites that fired against stop NAME's expected set"
  , "  exit status 3 when anything UNEXPECTED is present (a site outside the expected set, a full refusal area, task 1's stack low end touched)"
  , "trace-tool expect DECODED_JSON ROUTE STOP OUT_EXPECTED_JSON"
  , "  the refusal sites a decoded emulator capture fired per core, with counts, as route ROUTE stop STOP; added to OUT if it exists (replacing that route and stop)"
  , "trace-tool compare EMULATOR_JSON BODY_JSON OUT_JSON" ]

symbolsFrom :: FilePath -> IO [F.Symbol]
symbolsFrom path = B.readFile path >>= either die pure . F.parseSymbols

main :: IO ()
main = getArgs >>= \case
  "plan" : symbolsPath : out : options -> do
    (scope, resume) <- either die pure (planOptions options (PlanFull, Nothing))
    symbols <- symbolsFrom symbolsPath
    full <- either die pure (planWindows scope symbols)
    windows <- either die pure (maybe (Right full) (`resumePlan` full) resume)
    B.writeFile out (renderPlan windows)
    putStrLn ("plan: " ++ show (length windows) ++ " windows, " ++ show (sum (map windowBytes windows)) ++ " bytes, at most "
      ++ show (maxRequests `div` length windows) ++ " passes per read-ram run")
  "decode" : symbolsPath : ranges : root : out : options -> do
    (DecodeOptions pass sites imagePath expectedPath stop route, pairs) <- either die pure (decodeOptions options (DecodeOptions 0 Nothing Nothing Nothing Nothing Nothing))
    symbols <- symbolsFrom symbolsPath
    sources <- mapM (\(directory, planPath) -> do
      match <- B.readFile planPath >>= either (die . ((planPath ++ ": ") ++)) pure . matchPlan symbols
      readSource directory match) pairs
    full <- case map (matchFull . sourceMatch) sources of
      first : others | all (== first) others -> pure first
      _ -> die "the captures' plans come from different plan scopes"
    resolution <- loadResolution symbols ranges root sites
    image <- traverse B.readFile imagePath
    decoded <- either die pure (decodeSources resolution symbols image full pass sources)
    checked <- case (expectedPath, stop) of
      (Just path, Just name) -> do
        expected <- B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . (parseExpected >=> selectExpected name route)
        check <- either die pure (checkGuards expected (decodedJson decoded))
        pure (Just (withGuardCheck path expected check (decodedJson decoded), check))
      (Nothing, Nothing) -> pure Nothing
      _ -> die "--expected and --stop go together"
    L.writeFile out (encode (maybe (decodedJson decoded) fst checked))
    putStrLn ("decode: " ++ show (length full - length (decodedMissing decoded)) ++ " of " ++ show (length full)
      ++ " windows from " ++ show (length sources) ++ " captures, " ++ show (length (decodedEvents decoded)) ++ " records, "
      ++ show (length (decodedMissing decoded)) ++ " missing")
    case checked of
      Just (_, check) -> putStrLn ("expected guards: " ++ show (length (checkUnexpected check)) ++ " unexpected, " ++ show (length (checkOver check)) ++ " over expected")
      Nothing -> pure ()
    when (decodedUnexpected decoded) (putStrLn "task 1's stack low end: touched (UNEXPECTED)")
    when (decodedUnexpected decoded || maybe False (guardUnexpected . snd) checked) (exitWith (ExitFailure 3))
  ["expect", decodedPath, route, stop, out] -> do
    decoded <- B.readFile decodedPath >>= either (die . ((decodedPath ++ ": ") ++)) pure . eitherDecodeStrict'
    entry <- either (die . ((decodedPath ++ ": ") ++)) pure (expectFrom route stop decoded)
    exists <- doesFileExist out
    entries <- if exists then B.readFile out >>= either (die . ((out ++ ": ") ++)) pure . parseExpected else pure []
    B.writeFile out (renderExpected (mergeExpected entry entries))
    putStrLn ("expect: route " ++ route ++ " stop " ++ stop ++ ", " ++ show (length (expectedSites entry)) ++ " site(s) fired")
  ["compare", emulator, body, out] -> do
    let load path = B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . eitherDecodeStrict'
    e <- load emulator
    b <- load body
    L.writeFile out (encode (compareRuns e b))
  _ -> die usage
  where
    planOptions options acc@(scope, resume) = case options of
      [] -> Right acc
      "--scope" : "full" : rest -> planOptions rest (PlanFull, resume)
      "--scope" : "minimal" : rest -> planOptions rest (PlanMinimal, resume)
      "--resume-from" : n : rest | [(i, "")] <- reads n -> planOptions rest (scope, Just i)
      _ -> Left usage
    decodeOptions options acc = case options of
      "--pass" : n : rest | [(p, "")] <- reads n, p >= 0 -> decodeOptions rest acc { optionPass = p }
      "--sites" : path : rest -> decodeOptions rest acc { optionSites = Just path }
      "--image" : path : rest -> decodeOptions rest acc { optionImage = Just path }
      "--expected" : path : rest -> decodeOptions rest acc { optionExpected = Just path }
      "--stop" : name : rest -> decodeOptions rest acc { optionStop = Just name }
      "--route" : name : rest -> decodeOptions rest acc { optionRoute = Just name }
      pairs@(_ : _ : _) | even (length pairs) -> Right (acc, chunk pairs)
      _ -> Left usage
    chunk (a : b : rest) = (a, b) : chunk rest
    chunk _ = []

data DecodeOptions = DecodeOptions
  { optionPass :: Int, optionSites, optionImage, optionExpected, optionStop, optionRoute :: Maybe String }
