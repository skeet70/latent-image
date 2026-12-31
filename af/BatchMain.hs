{-# LANGUAGE ScopedTypeVariables #-}
module Main (main) where

import AF.Batch (runBatch)
import Control.Exception (IOException, catch)
import FujiAF.Host (callerPaths, failH)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = run `catch` \(errorValue :: IOException) -> do
  hPutStrLn stderr ("af-batch: " ++ show errorValue)
  exitFailure

run :: IO ()
run = do
  arguments <- getArgs
  case arguments of
    binary : rest -> case rest of
      ["--spec", spec, "--output", output] -> do
        paths <- callerPaths [spec, output]
        case paths of
          [specPath, outputPath] -> runBatch binary specPath outputPath
          _ -> failH usage
      _ -> failH usage
    _ -> failH usage
  where
    usage = "usage: af-batch DECISION_BINARY --spec SPEC.json --output RUN.jsonl"
