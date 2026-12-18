{-# LANGUAGE OverloadedStrings #-}
module PlaybackJournal (JournalRecovery (..), PlaybackSample (..), playbackSeed, recoverPlayback) where

import Control.Monad (unless)
import Data.Bits (shiftL)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.FixedImage.Record (crc32)
import SdBootCard (JournalSlot, readJournalSlots, slotFirstSector, slotSectorCount)

data PlaybackSample = PlaybackSample
  { sampleBuild :: Word32, sampleTick :: Word32, previewBytes :: Word32, imageBytes :: Word32
  , firstReadStatus :: Word32, secondReadStatus :: Word32, mediaCapacity :: Word32
  } deriving (Eq, Show)

data JournalRecovery = SeedOnly | PriorOnly | PlaybackComplete PlaybackSample deriving (Eq, Show)

slotBytes :: Int
slotBytes = 4096

header :: B.ByteString
header = "XM1JNL01PLAYJ001"

wordAt :: B.ByteString -> Int -> Word32
wordAt bytes start = sum [fromIntegral (B.index bytes (start + i)) `shiftL` (8 * i) | i <- [0..3]]

leWord :: Word32 -> B.ByteString
leWord word = B.pack [fromIntegral (word `div` 256^i) | i <- [0..3 :: Int]]

seedSlot :: B.ByteString
seedSlot = body <> leWord (crc32 body)
  where body = header <> leWord 1 <> B.replicate (slotBytes - 24) 0

emptySlot :: B.ByteString
emptySlot = B.concat [B.replicate 512 value | value <- [0xa0..0xa7]]

playbackSeed :: B.ByteString
playbackSeed = seedSlot <> emptySlot

readSlot :: B.ByteString -> JournalSlot -> Either String B.ByteString
readSlot card slot = do
  unless (slotSectorCount slot == 8) (Left "the playback journal requires eight sectors per slot")
  let bytes = B.take slotBytes (B.drop (fromIntegral (slotFirstSector slot * 512)) card)
  unless (B.length bytes == slotBytes) (Left "the card prefix does not contain the entire journal slot")
  pure bytes

recoverPlayback :: B.ByteString -> Either String JournalRecovery
recoverPlayback card = do
  (a, b) <- readJournalSlots card
  first <- readSlot card a
  unless (first == seedSlot) (Left "the playback journal seed is missing or changed")
  second <- readSlot card b
  pure (if second == emptySlot then SeedOnly else maybe PriorOnly PlaybackComplete (decode second))
  where
    decode bytes
      | B.take 16 bytes /= header || wordAt bytes 16 /= 2 = Nothing
      | B.any (/= 0) (B.take (slotBytes - 52) (B.drop 48 bytes)) = Nothing
      | wordAt bytes (slotBytes - 4) /= crc32 (B.take (slotBytes - 4) bytes) = Nothing
      | otherwise = case map (wordAt bytes) [20,24..44] of
          [build, tick, preview, image, first, second, capacity]
            | build /= 0, preview /= 0, image /= 0, first == 0, second == 0, slotEnd <= capacity ->
                Just (PlaybackSample build tick preview image first second capacity)
          _ -> Nothing
    slotEnd = 65792
