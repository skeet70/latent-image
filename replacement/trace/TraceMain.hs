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
  [ "trace-tool plan SYMBOLS OUT_PLAN_JSON [--log-store full|header]"
  , "trace-tool decode PLAN_JSON SYMBOLS CAPTURE_DIR FUNCTION_RANGES_TSV REPO_ROOT OUT_JSON [--pass N] [--sites SITES_JSON]"
  , "trace-tool compare EMULATOR_JSON BODY_JSON OUT_JSON" ]

symbolsFrom :: FilePath -> IO [F.Symbol]
symbolsFrom path = B.readFile path >>= either die pure . F.parseSymbols

main :: IO ()
main = getArgs >>= \case
  ["plan", symbols, out] -> plan symbols out LogStoreFull
  ["plan", symbols, out, "--log-store", "full"] -> plan symbols out LogStoreFull
  ["plan", symbols, out, "--log-store", "header"] -> plan symbols out LogStoreHeader
  "decode" : planPath : symbolsPath : capture : ranges : root : out : options -> do
    (pass, sites) <- either die pure (decodeOptions options (0, Nothing))
    symbols <- symbolsFrom symbolsPath
    windows <- B.readFile planPath >>= either die pure . matchPlan symbols
    resolution <- loadResolution ranges root sites
    captured <- readCapture capture pass windows
    decoded <- either die pure (decodeCapture resolution symbols windows captured)
    L.writeFile out (encode (decodedJson decoded))
    putStrLn ("decode: " ++ show (length windows - length (decodedMissing decoded)) ++ " of " ++ show (length windows)
      ++ " windows, " ++ show (length (decodedEvents decoded)) ++ " records, " ++ show (length (decodedMissing decoded)) ++ " missing")
  ["compare", emulator, body, out] -> do
    let load path = B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . eitherDecodeStrict'
    e <- load emulator
    b <- load body
    L.writeFile out (encode (compareRuns e b))
  _ -> die usage
  where
    plan symbolsPath out store = do
      symbols <- symbolsFrom symbolsPath
      windows <- either die pure (planWindows store symbols)
      B.writeFile out (renderPlan windows)
      putStrLn ("plan: " ++ show (length windows) ++ " windows, " ++ show (sum (map windowBytes windows)) ++ " bytes, at most "
        ++ show (maxRequests `div` length windows) ++ " passes per read-ram run")
    decodeOptions options acc@(pass, sites) = case options of
      [] -> Right acc
      "--pass" : n : rest | [(p, "")] <- reads n, p >= 0 -> decodeOptions rest (p, sites)
      "--sites" : path : rest -> decodeOptions rest (pass, Just path)
      _ -> Left usage
