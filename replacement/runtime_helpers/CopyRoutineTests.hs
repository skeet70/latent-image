module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Replacement.RuntimeHelpers.Contract (Extent (..), Image (..), Run (..), runs)
import Replacement.RuntimeHelpers.CopyRoutine
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = do
  arguments <- getArgs
  strings <- B.readFile (concat (take 1 arguments))
  start <- case [extentStart (runExtent run) | run <- runs Image4, runName run == "strings"] of
    [start] -> pure start
    _ -> fail "no strings run"
  let linked = B.take copyLength (B.drop (fromIntegral (copyStart - start)) strings)
      changed = B.map (+ 1) (B.take 1 linked) <> B.drop 1 linked
      checks =
        [ ("the linked copy is the declared owned one", installedCopy linked == Right ownedCopy)
        , ("the owned declaration lists the linked copy's loads and stores", decodedAccesses linked == (copyLoads ownedCopy, copyStores ownedCopy))
        , ("a changed copy is refused", isLeft (installedCopy changed))
        , ("a truncated copy is refused", isLeft (installedCopy (B.drop 4 linked)))
        ]
      failed = [name | (name, False) <- checks]
  mapM_ putStrLn failed
  unless (null failed) exitFailure
