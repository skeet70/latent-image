module ExperimentCallLayout
  ( experimentTask1PumpCallIdentity
  , experimentTask1PumpCallAbiVersion
  , experimentTask1PumpCallSite
  , experimentTask1PumpCallOldWord
  , experimentTask1PumpCallNextWord
  , experimentTask1PumpTarget
  , experimentTask1PumpEntries
  , experimentTask1PumpTableOffset
  , experimentTask1PumpInstallerExtent
  , encodeA32Call
  ) where

import Data.Bits ((.&.), (.|.))
import Data.Word (Word32)

experimentTask1PumpCallIdentity :: String
experimentTask1PumpCallIdentity = "task1-pump-call-v1"

experimentTask1PumpCallAbiVersion :: Word32
experimentTask1PumpCallAbiVersion = 8

experimentTask1PumpCallSite, experimentTask1PumpCallOldWord, experimentTask1PumpCallNextWord, experimentTask1PumpTarget :: Word32
experimentTask1PumpCallSite = 0x00c23274
experimentTask1PumpCallOldWord = 0xebff62a9
experimentTask1PumpCallNextWord = 0xeaffff41
experimentTask1PumpTarget = 0x00bfbd20

experimentTask1PumpEntries :: Word32 -> (Word32, Word32, Word32)
experimentTask1PumpEntries installer = (installer + 0x5ac, installer + 0x7c0, installer + 0x7ec)

experimentTask1PumpTableOffset, experimentTask1PumpInstallerExtent :: Word32
experimentTask1PumpTableOffset = 0x9d0
experimentTask1PumpInstallerExtent = 0xae0

encodeA32Call :: Word32 -> Word32 -> Either String Word32
encodeA32Call site target
  | displacement `mod` 4 /= 0 = Left "A32 BL target is not word-aligned"
  | displacement < -0x02000000 || displacement > 0x01fffffc = Left "A32 BL target is out of range"
  | otherwise = Right (0xeb000000 .|. fromIntegral ((displacement `div` 4) .&. 0x00ffffff))
 where
  displacement = toInteger target - toInteger site - 8
