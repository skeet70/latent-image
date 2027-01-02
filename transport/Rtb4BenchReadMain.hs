module Main (main) where

import Control.Exception (Handler(..), IOException, catches, displayException)
import qualified FujiAF.Broker as P
import FujiAF.Rtb4KernelLease (runKernelBenchRead)
import FujiAF.Rtb4ReadStage (loadGuardedPlan)
import System.Environment (getArgs)
import System.Exit (die)

usage :: String
usage = "rtb4-bench-read GUARDED_PLAN PROTECTED_OUTPUT_ROOT\nReads a non-camera bench peer on the already armed first epoch. Does not arm or attest cut or retirement.\n"

run :: [String] -> IO ()
run ["--help"] = putStr usage
run [plan, output] = do
  guarded <- loadGuardedPlan plan
  runKernelBenchRead guarded output
  putStrLn "RTB4 bench exchange sealed"
run _ = die usage

main :: IO ()
main = (getArgs >>= run) `catches`
  [ Handler (\(P.BrokerFailure message) -> die message)
  , Handler (die . displayException :: IOException -> IO ())
  ]
