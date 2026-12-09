{-# LANGUAGE OverloadedStrings #-}
-- | The lens-detect-deasserted scenario against the canonical FujiMod X-M1 run document.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), eitherDecodeFileStrict)
import qualified Data.Aeson.KeyMap as KM
import Data.Either (isLeft)
import qualified Data.Vector as V
import Emulation.LensDetect
import System.Environment (getArgs)
import System.Exit (die, exitFailure)

-- | The document with the serial_gpio port-0 input word replaced, by an independent traversal.
withPort0 :: Value -> Value -> Value
withPort0 word (Object document) = Object (adjust devices "devices" document)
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
    levels (Array items) = Array (items V.// [(lensDetectPort, word)])
    levels other = other
withPort0 _ other = other

expect :: String -> Bool -> IO Bool
expect name ok = putStrLn ((if ok then "ok   " else "FAIL ") ++ name) >> pure ok

main :: IO ()
main = do
  path <- getArgs >>= \arguments -> case arguments of
    [single] -> pure single
    _ -> die "usage: lens-detect-tests RUN_DOCUMENT"
  canonical <- either die pure =<< eitherDecodeFileStrict path
  results <- case lensDetectDeasserted canonical of
    Left problem -> (: []) <$> expect ("the canonical document is accepted: " ++ problem) False
    Right scenario -> sequence
      [ expect "the canonical port-0 word 0xe6c becomes 0xe7c and nothing else changes"
          (withPort0 (Number 0xe6c) canonical == canonical && withPort0 (Number 0xe7c) canonical == scenario)
      , expect "an already deasserted document is refused" (isLeft (lensDetectDeasserted scenario))
      , expect "a document without the GPIO node is refused"
          (isLeft (lensDetectDeasserted (Object (KM.fromList [("devices", Object (KM.fromList [("nodes", Array V.empty)]))]))))
      ]
  unless (and results) exitFailure
