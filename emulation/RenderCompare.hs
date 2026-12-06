module Main (main) where

import Control.Exception (IOException, try)
import Control.Monad (unless)
import qualified Data.Text as T
import Emulation.RenderComparison (CaptureLabel (..), compareRenderReceiptCaptures, compareRenderReceiptsWithExclusions)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath (isAbsolute, (</>))

main :: IO ()
main = do
  arguments <- getArgs
  (reference, candidate, output, exclusions, captures) <- case arguments of
    before : after : destination : rest | Just (exclusions, captures) <- options Nothing Nothing rest -> pure (before, after, destination, exclusions, captures)
    _ -> die "usage: render-compare REFERENCE_E2E_RESULT CANDIDATE_E2E_RESULT NEW_OUTPUT_JSON [--clock-exclusions JSON] [--captures LABEL,...]; relative artifact paths resolve beside their referencing JSON document"
  workspace <- lookupEnv "BUILD_WORKSPACE_DIRECTORY"
  let resolve path = if isAbsolute path then path else maybe path (</> path) workspace
      compare' = maybe compareRenderReceiptsWithExclusions compareRenderReceiptCaptures captures
  outcome <- try (compare' (resolve reference) (resolve candidate) (resolve output) (resolve <$> exclusions)) :: IO (Either IOException Bool)
  case outcome of
    Left problem -> die ("render-compare: " ++ show problem)
    Right equal -> unless equal exitFailure
 where
  options exclusions captures rest = case rest of
    [] -> Just (exclusions, captures)
    "--clock-exclusions" : path : more | exclusions == Nothing -> options (Just path) captures more
    "--captures" : labels : more | captures == Nothing, not (null labels) ->
      options exclusions (Just (map CaptureLabel (T.splitOn (T.pack ",") (T.pack labels)))) more
    _ -> Nothing
