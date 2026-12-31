-- | The 64-bit divide bodies an image can hold at 'divideStart'.
module Replacement.RuntimeHelpers.LongDivide
  ( LongDivide (..)
  , divideStart
  , divideLength
  , divideDigest
  , installedDivide
  ) where

import qualified Data.ByteString as B
import Data.List (find)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)

data LongDivide = StockDivide | OwnedDivide
  deriving (Bounded, Enum, Eq, Show)

divideStart :: Word32
divideStart = 0x89be8c

divideLength :: Int
divideLength = 0xac4

-- | SHA-256 of the 'divideLength' bytes at 'divideStart'.
divideDigest :: LongDivide -> String
divideDigest body = case body of
  StockDivide -> "3f2c0c56180d6cca46c2fff44013029577d90d9ad75838f2065f8f6911a72798"
  OwnedDivide -> "8f70f0cbac7a6fe327d33cbb0da992f0bf11e68e766065ab4a90ebd46c5f1637"

installedDivide :: B.ByteString -> Either String LongDivide
installedDivide bytes =
  maybe (Left "the installed 64-bit divide is neither stock's nor the owned one") Right (find ((== sha256Hex (sha256 bytes)) . divideDigest) [minBound .. maxBound])
