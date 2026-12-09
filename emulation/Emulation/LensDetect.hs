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

import Data.Aeson (Value)
import Emulation.GpioInput (inputBit, setInputBit)

lensDetectPort :: Int
lensDetectPort = 0

lensDetectBit :: Int
lensDetectBit = 4

-- | The run document with the lens-detect input deasserted; refuses a document whose GPIO node
-- is missing, ambiguous or already deasserted.
lensDetectDeasserted :: Value -> Either String Value
lensDetectDeasserted document = do
  deasserted <- inputBit lensDetectPort lensDetectBit document
  if deasserted
    then Left "lens detect input is already deasserted"
    else setInputBit lensDetectPort lensDetectBit document
