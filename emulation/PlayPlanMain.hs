-- | Writes a PLAY read plan: @play-plan kd1|kd2|rt1|app1a|app1b|pl1|fb1|pl2|root1|kd3a|kd3b|kd4a|log|kd4b|sp1|adc1|clk1|in1|fb3@.
module Main (main) where

import Data.Aeson (encode)
import qualified Data.ByteString.Lazy.Char8 as L
import Emulation.PlayPlan (parsePlan, playWindows)
import qualified FujiAF.Host as H
import Replacement.RootTask.ReadRam (planJson)
import System.Environment (getArgs)

main :: IO ()
main = getArgs >>= \args -> case args of
  [name] | Just plan <- parsePlan name -> L.putStrLn (encode (planJson (playWindows plan 0xadff20)))
  _ -> H.failH "usage: play-plan kd1|kd2|rt1|app1a|app1b|pl1|fb1|pl2|root1|kd3a|kd3b|kd4a|log|kd4b|sp1|adc1|clk1|in1|fb3"
