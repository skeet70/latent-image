-- | What a start does with the clock chip's status byte, which stock's `0x6a5aac` reads and classes by the rows at
-- `0x7cb794`.
module Replacement.Witness.StartStatus (Start (..), startOf) where

import Data.Bits (testBit, (.&.))
import Data.Word (Word32)

-- | `startRequests` counts the calls of the backup-register writer `0x6a59b8` up to the end of start-up, or through
-- power-off for a start that ends there.
data Start = Start {startGoesOn :: Bool, startRequests :: Word32} deriving (Eq, Show)

-- | Every start writes at `0xaca510` and `0x6a5b30`. `0x69cfa4` then writes once and goes on, writes once and powers off,
-- or, on bit 7, writes the chip's six set-up values and powers off; power-off writes once more at `0x6a5c8c`. A status in
-- the last case here still powers off when bit 5 of `0x400a0000` is clear and bit 2 of the unmasked status is too.
startOf :: Word32 -> Start
startOf status
  | testBit status 7 = Start False 9
  | status .&. 0xc0 == 0x40 = Start True 3
  | status .&. 0xc1 == 0x01 || status .&. 0xd3 == 0x02 = Start False 4
  | otherwise = Start True 3
