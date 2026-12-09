{-# LANGUAGE LambdaCase #-}
module Main (main) where

import Data.Aeson (eitherDecodeStrict', encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified FujiAF.FirstStage as F
import Replacement.Trace.Compare
import Replacement.Trace.Decode
import Replacement.Trace.Plan
import System.Environment (getArgs)
import System.Exit (die)

usage :: String
usage = unlines
  [ "trace-tool plan SYMBOLS OUT_PLAN_JSON [--log-store full|header] [--resume-from WINDOW]"
  , "trace-tool decode SYMBOLS FUNCTION_RANGES_TSV REPO_ROOT OUT_JSON [--pass N] [--sites SITES_JSON] CAPTURE_DIR PLAN_JSON [CAPTURE_DIR PLAN_JSON ...]"
  , "  captures are one boot's attaches in order; each window comes from the first capture holding it"
  , "trace-tool compare EMULATOR_JSON BODY_JSON OUT_JSON" ]

symbolsFrom :: FilePath -> IO [F.Symbol]
symbolsFrom path = B.readFile path >>= either die pure . F.parseSymbols

main :: IO ()
main = getArgs >>= \case
  "plan" : symbolsPath : out : options -> do
    (store, resume) <- either die pure (planOptions options (LogStoreFull, Nothing))
    symbols <- symbolsFrom symbolsPath
    full <- either die pure (planWindows store symbols)
    windows <- either die pure (maybe (Right full) (`resumePlan` full) resume)
    B.writeFile out (renderPlan windows)
    putStrLn ("plan: " ++ show (length windows) ++ " windows, " ++ show (sum (map windowBytes windows)) ++ " bytes, at most "
      ++ show (maxRequests `div` length windows) ++ " passes per read-ram run")
  "decode" : symbolsPath : ranges : root : out : options -> do
    (pass, sites, pairs) <- either die pure (decodeOptions options (0, Nothing))
    symbols <- symbolsFrom symbolsPath
    sources <- mapM (\(directory, planPath) -> do
      match <- B.readFile planPath >>= either (die . ((planPath ++ ": ") ++)) pure . matchPlan symbols
      readSource directory match) pairs
    full <- case map (matchFull . sourceMatch) sources of
      first : others | all (== first) others -> pure first
      _ -> die "the captures' plans come from different full plans (log-store choice)"
    resolution <- loadResolution ranges root sites
    decoded <- either die pure (decodeSources resolution symbols full pass sources)
    L.writeFile out (encode (decodedJson decoded))
    putStrLn ("decode: " ++ show (length full - length (decodedMissing decoded)) ++ " of " ++ show (length full)
      ++ " windows from " ++ show (length sources) ++ " captures, " ++ show (length (decodedEvents decoded)) ++ " records, "
      ++ show (length (decodedMissing decoded)) ++ " missing")
  ["compare", emulator, body, out] -> do
    let load path = B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . eitherDecodeStrict'
    e <- load emulator
    b <- load body
    L.writeFile out (encode (compareRuns e b))
  _ -> die usage
  where
    planOptions options acc@(store, resume) = case options of
      [] -> Right acc
      "--log-store" : "full" : rest -> planOptions rest (LogStoreFull, resume)
      "--log-store" : "header" : rest -> planOptions rest (LogStoreHeader, resume)
      "--resume-from" : n : rest | [(i, "")] <- reads n -> planOptions rest (store, Just i)
      _ -> Left usage
    decodeOptions options (pass, sites) = case options of
      "--pass" : n : rest | [(p, "")] <- reads n, p >= 0 -> decodeOptions rest (p, sites)
      "--sites" : path : rest -> decodeOptions rest (pass, Just path)
      pairs@(_ : _ : _) | even (length pairs) -> Right (pass, sites, chunk pairs)
      _ -> Left usage
    chunk (a : b : rest) = (a, b) : chunk rest
    chunk _ = []
