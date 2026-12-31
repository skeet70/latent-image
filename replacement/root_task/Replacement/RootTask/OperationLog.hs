-- | Closes stock's operation log in an image: the gate `0xed45f8` both log writers call takes event class 0, which it
-- refuses whatever configuration item 0x266 holds.
module Replacement.RootTask.OperationLog
  ( closeOperationLog
  , logClosed
  , logGate
  ) where

import Data.Bits (shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Unsafe as BU
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Numeric (showHex)

-- | The gate's entry and end.
logGate :: (Word32, Word32)
logGate = (0xed45f8, 0xed468c)

stockGateDigest :: String
stockGateDigest = "7defcf20f302ea007b399665a9203cb861e68756639e66583632e940350938ce"

-- | The gate's calls in writers `0xed468c` and `0xed485c`.
gateCalls :: [Word32]
gateCalls = [0xed46d8, 0xed4898]

-- | @mov r4, r0@ to @mov r4, #0@.
classWord :: (Word32, Word32, Word32)
classWord = (0xed4600, 0xe1a04000, 0xe3a04000)

logClosed :: B.ByteString -> Bool
logClosed boot = sha256Hex (sha256 (B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot))) == closedGateDigest
  where (low, high) = logGate

closedGateDigest :: String
closedGateDigest = "e2b53a406af482857c52054508e12dbbeabd11b4b40b025e9bf13c9e0048944d"

-- | The word to replace in an FFBOOT, as address, preimage and replacement. Refused: a gate that is not stock's, or
-- a branch into it other than its two calls.
closeOperationLog :: B.ByteString -> Either String (Word32, Word32, Word32)
closeOperationLog boot
  | toInteger (B.length boot) < toInteger high = Left "the image ends below the operation-log gate"
  | sha256Hex (sha256 (B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot))) /= stockGateDigest =
      Left "the operation-log gate is not stock's"
  | calls /= [(call, low) | call <- gateCalls] =
      Left ("branches into the operation-log gate differ from its two calls: "
        ++ unwords [showHex pc "" ++ "->" ++ showHex target "" | (pc, target) <- calls])
  | otherwise = Right classWord
  where
    (low, high) = logGate
    calls =
      [ (pc, target)
      | pc <- [0, 4 .. fromIntegral (B.length boot) - 4]
      , pc < low || pc >= high
      , let word = wordAt (fromIntegral pc)
      , word .&. 0x0e000000 == 0x0a000000
      , let target = pc + 8 + signed (word .&. 0xffffff)
      , target >= low && target < high ]
    signed offset = (if offset >= 0x800000 then offset .|. 0xff000000 else offset) `shiftL` 2
    wordAt at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (BU.unsafeIndex boot (at + i))) 0 [0 .. 3]
