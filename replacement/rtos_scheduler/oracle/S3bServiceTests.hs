module Main (main) where

import Control.Monad (unless)
import Data.Either (isLeft)
import Replacement.RtosScheduler.S3bService
import System.Exit (exitFailure)

everyService :: [(Bool, Service)]
everyService = [(b, s) | b <- [False, True], s <- [minBound .. maxBound]]

main :: IO ()
main = do
  let chosen selection = [key | key@(b, s) <- everyService, selects selection b s]
      split (b, s) = either error id (parseServiceSelection ((if b then "B:" else "A:") ++ show s))
      twelve = map split everyService
      checks =
        [ ("named services only", fmap chosen (parseServiceSelection "B:Wake,B:CancelWake,B:InterruptWake") == Right [(True, Wake), (True, InterruptWake), (True, CancelWake)])
        , ("default selects all twelve", chosen allServices == everyService)
        , ("unknown service refused", isLeft (parseServiceSelection "B:Sleep"))
        , ("unknown domain refused", isLeft (parseServiceSelection "C:Wake"))
        , ("a split binds only its own service", boundSymbols (split (False, Activate)) False == ["xm1_s3b_activate"] && null (boundSymbols (split (False, Activate)) True))
        , ("twelve single-service splits partition", checkPartition twelve == Right ())
        , ("two domain splits partition", checkPartition [either error id (parseServiceSelection d) | d <- ["A:Activate,A:InterruptActivate,A:CancelActivation,A:Wake,A:InterruptWake,A:CancelWake", "B:Activate,B:InterruptActivate,B:CancelActivation,B:Wake,B:InterruptWake,B:CancelWake"]] == Right ())
        , ("a service bound in two splits refused", isLeft (checkPartition (split (False, Activate) : twelve)))
        , ("a service bound in no split refused", isLeft (checkPartition (drop 1 twelve)))
        ]
      failed = [name | (name, False) <- checks]
  unless (null failed) (mapM_ putStrLn failed >> exitFailure)
