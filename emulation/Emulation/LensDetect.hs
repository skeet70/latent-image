{-# LANGUAGE OverloadedStrings #-}
-- | The declared "lens detect deasserted" scenario of a FujiMod X-M1 run document.
--
-- Stock 1.50 polls GPIO inputs from the table at @0x00828120@ (28-byte rows; image 4 bytes).
-- Row @0x0082821c@ carries code @0x38@, kind 2 (GPIO), operand port 0 bit 4 and asserted level 0;
-- @0x006a0888@ samples @0xfff89000 + 0x14 + port*0x40@ and compares the bit with that level. An
-- asserted row reaches the UI as the lens-detect notification @0x38@ through the input queue that
-- @0x006a1d7c@ drains. The canonical document's port-0 input word @0xe6c@ holds bit 4 at 0, so
-- stock sees a lens detected and then silent. This scenario holds the bit at 1 from reset, so no
-- detect notification is raised; it is an input level, not a write to guest memory.
module Emulation.LensDetect (lensDetectDeasserted, lensDetectPort, lensDetectBit) where

import Data.Aeson (Value (..))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (setBit, testBit)
import qualified Data.Vector as V

lensDetectPort :: Int
lensDetectPort = 0

lensDetectBit :: Int
lensDetectBit = 4

-- | The run document with the lens-detect input deasserted; refuses a document whose GPIO node
-- is missing, ambiguous or already deasserted.
lensDetectDeasserted :: Value -> Either String Value
lensDetectDeasserted (Object document) = do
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
  level <- case levels V.!? lensDetectPort of
    Just (Number word) | word >= 0, word == fromIntegral (truncate word :: Integer) -> Right (truncate word :: Integer)
    _ -> Left "serial_gpio input_levels lacks port 0"
  if testBit level lensDetectBit
    then Left "lens detect input is already deasserted"
    else do
      let levels' = levels V.// [(lensDetectPort, Number (fromIntegral (setBit level lensDetectBit)))]
          options' = KM.insert "input_levels" (Array levels') options
          model' = KM.insert "options" (Object options') model
          node' = KM.insert "model" (Object model') node
          devices' = KM.insert "nodes" (Array (nodes V.// [(index, Object node')])) devices
      Right (Object (KM.insert "devices" (Object devices') document))
  where
    object' (Object value) = Right value
    object' _ = Left "run document node is not an object"
    field key value = maybe (Left ("run document lacks " ++ show key)) object' (KM.lookup key value)
    array key value = case KM.lookup key value of
      Just (Array items) -> Right items
      _ -> Left ("run document lacks array " ++ show key)
lensDetectDeasserted _ = Left "run document is not an object"
