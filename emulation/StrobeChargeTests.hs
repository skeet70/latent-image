{-# LANGUAGE OverloadedStrings #-}
-- | The strobe charge-done input against the canonical FujiMod X-M1 run document.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), eitherDecodeFileStrict)
import qualified Data.Aeson.KeyMap as KM
import Data.Either (isLeft)
import qualified Data.Vector as V
import Emulation.LensDetect (lensDetectDeasserted)
import Emulation.StrobeCharge
import System.Environment (getArgs)
import System.Exit (die, exitFailure)

-- | The document with one serial_gpio input word replaced, by an independent traversal.
withPort :: Int -> Value -> Value -> Value
withPort port word (Object document) = Object (adjust devices "devices" document)
  where
    adjust f key fields = maybe fields (\value -> KM.insert key (f value) fields) (KM.lookup key fields)
    devices (Object fields) = Object (adjust nodes "nodes" fields)
    devices other = other
    nodes (Array items) = Array (V.map node items)
    nodes other = other
    node (Object fields) | KM.lookup "name" fields == Just (String "serial_gpio") = Object (adjust model "model" fields)
    node other = other
    model (Object fields) = Object (adjust options "options" fields)
    model other = other
    options (Object fields) = Object (adjust levels "input_levels" fields)
    options other = other
    levels (Array items) = Array (items V.// [(port, word)])
    levels other = other
withPort _ _ other = other

expect :: String -> Bool -> IO Bool
expect name ok = putStrLn ((if ok then "ok   " else "FAIL ") ++ name) >> pure ok

main :: IO ()
main = do
  path <- getArgs >>= \arguments -> case arguments of
    [single] -> pure single
    _ -> die "usage: strobe-charge-tests RUN_DOCUMENT"
  canonical <- either die pure =<< eitherDecodeFileStrict path
  results <- case (strobeChargeInput ChargeNotDone canonical, strobeChargeInput ChargeDone canonical) of
    (Right notDone, Right done) -> sequence
      [ expect "not done turns the canonical port-7 word 0 into 4 and changes nothing else"
          (withPort strobeChargePort (Number 0) canonical == canonical && withPort strobeChargePort (Number 4) canonical == notDone)
      , expect "done leaves the canonical document unchanged" (done == canonical)
      , expect "a document already reading not done is refused for both levels"
          (isLeft (strobeChargeInput ChargeNotDone notDone) && isLeft (strobeChargeInput ChargeDone notDone))
      , expect "a lens-detect-deasserted document takes the charge input on its own port"
          (either (const False) (\lens -> fmap (withPort strobeChargePort (Number 0)) (strobeChargeInput ChargeNotDone lens) == Right lens)
            (lensDetectDeasserted canonical))
      , expect "a document without the GPIO node is refused"
          (isLeft (strobeChargeInput ChargeNotDone (Object (KM.fromList [("devices", Object (KM.fromList [("nodes", Array V.empty)]))]))))
      ]
    (Left problem, _) -> (: []) <$> expect ("the canonical document is accepted: " ++ problem) False
    (_, Left problem) -> (: []) <$> expect ("the canonical document is accepted: " ++ problem) False
  unless (and results) exitFailure
