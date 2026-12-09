{-# LANGUAGE OverloadedStrings #-}
-- | Input levels of a FujiMod X-M1 run document's @serial_gpio@ node: one word per port in
-- @devices.nodes[serial_gpio].model.options.input_levels@, read by stock at @0xfff89000 + 0x14 + port*0x40@.
-- A declared scenario changes one input bit; it is an input level, not a write to guest memory.
module Emulation.GpioInput (inputBit, setInputBit) where

import Data.Aeson (Value (..))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (setBit, testBit)
import qualified Data.Vector as V

-- | The document's level of input bit BIT on port PORT.
inputBit :: Int -> Int -> Value -> Either String Bool
inputBit port bit document = do
  (_, levels) <- gpioLevels document
  (`testBit` bit) <$> portWord port levels

-- | The document with input bit BIT on port PORT set; refuses a document whose GPIO node is missing or ambiguous,
-- whose port is missing, or whose bit is already set.
setInputBit :: Int -> Int -> Value -> Either String Value
setInputBit port bit document = do
  (rebuild, levels) <- gpioLevels document
  level <- portWord port levels
  if testBit level bit
    then Left ("serial_gpio port " ++ show port ++ " input bit " ++ show bit ++ " is already set")
    else Right (rebuild (levels V.// [(port, Number (fromIntegral (setBit level bit)))]))

portWord :: Int -> V.Vector Value -> Either String Integer
portWord port levels = case levels V.!? port of
  Just (Number word) | word >= 0, word == fromIntegral (truncate word :: Integer) -> Right (truncate word)
  _ -> Left ("serial_gpio input_levels lacks port " ++ show port)

-- | The input-level array and a function putting a replacement array back into the document.
gpioLevels :: Value -> Either String (V.Vector Value -> Value, V.Vector Value)
gpioLevels (Object document) = do
  devices <- field "devices" document
  nodes <- array "nodes" devices
  let gpio = [index | (index, Object node) <- zip [0 ..] (V.toList nodes), KM.lookup "name" node == Just (String "serial_gpio")]
  index <- case gpio of
    [single] -> Right single
    _ -> Left "run document needs exactly one serial_gpio node"
  node <- object' (nodes V.! index)
  model <- field "model" node
  options <- field "options" model
  levels <- array "input_levels" options
  let rebuild levels' =
        let options' = KM.insert "input_levels" (Array levels') options
            model' = KM.insert "options" (Object options') model
            node' = KM.insert "model" (Object model') node
            devices' = KM.insert "nodes" (Array (nodes V.// [(index, Object node')])) devices
        in Object (KM.insert "devices" (Object devices') document)
  Right (rebuild, levels)
  where
    object' (Object value) = Right value
    object' _ = Left "run document node is not an object"
    field key value = maybe (Left ("run document lacks " ++ show key)) object' (KM.lookup key value)
    array key value = case KM.lookup key value of
      Just (Array items) -> Right items
      _ -> Left ("run document lacks array " ++ show key)
gpioLevels _ = Left "run document is not an object"
