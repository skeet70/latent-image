-- | The guards' counters, last-refusal words and refusal records, as the USB windows of a guarded image show them.
module Replacement.RootTask.GuardWindows
  ( Window (..)
  , guardWindows
  , GuardReading (..)
  , Refused (..)
  , LastRefusal (..)
  , RecordedCall (..)
  , readGuards
  , refusedCount
  ) where

import Data.Bits (shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.RootTask.NandGuards (backupGuard, entryWord, guardIndex, lastWord, nandGuards)

data Window = Window {windowAddress :: Word32, windowBytes :: Int, windowPurpose :: String} deriving (Eq, Show)

-- | Core 0's counters, core 1's, the last refusal, and each core's refusal records. A record area ends at its last whole
-- record within a 248-byte read.
guardWindows :: [Window]
guardWindows =
  [ Window 0x40adbfc0 80 "guard request counts, core 0, by ENTRIES index"
  , Window 0x40adefc0 80 "guard request counts, core 1, by ENTRIES index"
  , Window (0x40000000 .|. entryWord) (fromIntegral (lastWord + 4 - entryWord)) "last refusal: index + 1 and field, then count, core and caller"
  , Window 0x40adf8f0 240 "refusal record counts, then core 0's first 14 records"
  , Window 0x40adfc00 240 "core 1's first 15 refusal records" ]

data Refused = Exactly Word32 | AtLeast Word32 deriving (Eq, Show)

data LastRefusal = LastRefusal
  { lastIndex :: Word32
  , lastField :: Word32  -- ^ the backup write's key, or the low 24 bits of the NAND request's offset
  , lastCore :: Int
  , lastCaller :: Word32
  } deriving (Eq, Show)

-- | A call a guard recorded, with the extent of a refused one.
data RecordedCall = RecordedCall
  { callIndex :: Word32
  , callCore :: Int
  , callClock :: Word32
  , callFrom :: Word32
  , callRefused :: Maybe (Word32, Word32)  -- ^ offset and length
  } deriving (Eq, Show)

data GuardReading = GuardReading
  { requestsByCore :: [(Word32, Word32, Word32)]  -- ^ index, core 0's requests, core 1's
  , refusedNand :: Word32
  , refusedBackup :: Refused
  , lastRefusal :: Maybe LastRefusal
  , recordedCalls :: [RecordedCall]
  } deriving (Eq, Show)

-- | How many of the 18 guards' requests were refused.
refusedCount :: GuardReading -> Refused
refusedCount reading = case refusedBackup reading of
  Exactly n -> Exactly (refusedNand reading + n)
  AtLeast n -> AtLeast (refusedNand reading + n)

-- | Decodes the `guardWindows` in order. A NAND guard refuses every request; the backup guard's refusals are what the
-- last-refusal count holds beyond them, and that count stops at 255.
readGuards :: [B.ByteString] -> Either String GuardReading
readGuards windows
  | map B.length windows /= map windowBytes guardWindows = Left "a guard window is missing or short"
  | [counts0, counts1, progress, area0, area1] <- windows =
      let count window index = word window (fromIntegral index)
          rows = [(index, count counts0 index, count counts1 index) | index <- map guardIndex nandGuards ++ [guardIndex backupGuard]]
          refusals = sum [a + b | (index, a, b) <- rows, index /= guardIndex backupGuard]
          backupRequests = sum [a + b | (index, a, b) <- rows, index == guardIndex backupGuard]
          entry = word progress 0
          final = word progress 1
          total = final `shiftR` 24
          backup | total == 255 = AtLeast (if refusals < 255 then 255 - refusals else 0)
                 | otherwise = Exactly (if total > refusals then total - refusals else 0)
      in if total < 255 && (total < refusals || total - refusals > backupRequests)
           then Left "the last-refusal count disagrees with the request counts"
           else Right (GuardReading rows refusals backup
             (if final == 0 then Nothing else Just (LastRefusal (entry `shiftR` 24 - 1) (entry .&. 0xffffff) (fromEnum (testBit final 23)) ((final .&. 0x7fffff) `shiftL` 2)))
             (calls 0 (word area0 0) (B.drop 16 area0) ++ calls 1 (word area0 1) area1))
  | otherwise = Left "a guard window is missing"
  where
    word :: B.ByteString -> Int -> Word32
    word bytes index = foldr (\i rest -> rest `shiftL` 8 .|. fromIntegral (B.index bytes (4 * index + i))) 0 [0 .. 3]
    calls :: Int -> Word32 -> B.ByteString -> [RecordedCall]
    calls core claimed bytes = pair core [ (word slot 0, word slot 1, word slot 2, word slot 3)
      | n <- [0 .. min (fromIntegral claimed) (B.length bytes `div` 16) - 1], let slot = B.take 16 (B.drop (16 * n) bytes) ]
    -- A call is an entry record, then for a refusal its operation and extent.
    pair core ((clock, tag, _, from) : rest)
      | kind tag == retainedEnter, Just index <- guardOf tag = case rest of
          (_, tag', operation, offset) : rest' | kind tag' == persistRefused, site tag' == site tag ->
            RecordedCall index core clock from (Just (offset, operation .&. 0xfffff)) : pair core rest'
          _ -> RecordedCall index core clock from Nothing : pair core rest
      | otherwise = pair core rest
    pair _ [] = []
    site tag = tag .&. 0xffff
    kind tag = (tag `shiftR` 16) .&. 0x7f
    guardOf tag = let index = site tag - 0x384 in if index <= guardIndex backupGuard then Just index else Nothing
    retainedEnter = 1
    persistRefused = 5
