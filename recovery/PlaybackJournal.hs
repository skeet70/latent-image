{-# LANGUAGE OverloadedStrings #-}
module PlaybackJournal
  (JournalRecovery (..), PlaybackSample (..), StartupSample (..), playbackSeed, startupSeed, recoverJournal
  , StartupLayout (..), bindStartupLayout) where

import Control.Monad (unless)
import Data.Bits (shiftL)
import qualified Data.ByteString as B
import Data.Word (Word32, Word64)
import Replacement.FixedImage.Record (crc32)
import SdBootCard (JournalCard (..), JournalSlot, partitionStart, readJournalCard, readJournalSlots, slotFirstSector, slotSectorCount)

data PlaybackSample = PlaybackSample
  { sampleBuild :: Word32, sampleTick :: Word32, previewBytes :: Word32, imageBytes :: Word32
  , firstReadStatus :: Word32, secondReadStatus :: Word32, mediaCapacity :: Word32
  } deriving (Eq, Show)

data StartupSample = StartupSample
  { startupBuild :: Word32, startupTick :: Word32, startupCapacity :: Word32
  , rootWords :: [Word32], applicationWords :: [Word32]
  } deriving (Eq, Show)

data JournalRecovery = SeedOnly | PriorOnly | PlaybackComplete PlaybackSample | StartupComplete StartupSample deriving (Eq, Show)

data JournalKind = Playback | Startup

slotBytes :: Int
slotBytes = 4096

header :: JournalKind -> B.ByteString
header Playback = "XM1JNL01PLAYJ001"
header Startup = "XM1JNL01BOOTJ001"

wordAt :: B.ByteString -> Int -> Word32
wordAt bytes start = sum [fromIntegral (B.index bytes (start + i)) `shiftL` (8 * i) | i <- [0..3]]

leWord :: Word32 -> B.ByteString
leWord word = B.pack [fromIntegral (word `div` 256^i) | i <- [0..3 :: Int]]

seedSlot :: JournalKind -> B.ByteString
seedSlot kind = body <> leWord (crc32 body)
  where body = header kind <> leWord 1 <> B.replicate (slotBytes - 24) 0

emptySlot :: B.ByteString
emptySlot = B.concat [B.replicate 512 value | value <- [0xa0..0xa7]]

playbackSeed :: B.ByteString
playbackSeed = seedSlot Playback <> emptySlot

startupSeed :: B.ByteString
startupSeed = seedSlot Startup <> emptySlot

data StartupLayout = StartupLayout
  { startupFirstLba :: Word32, startupCardSectors :: Word32, startupBootCrc :: Word32
  , startupBootSector :: B.ByteString
  }

bindStartupLayout :: B.ByteString -> Either String StartupLayout
bindStartupLayout prefix = do
  card <- readJournalCard prefix
  let (first, second) = journalSlots card
      lba = slotFirstSector first
      sectors = journalCardEnd card
  unless (journalPartition card == partitionStart && journalContents card == startupSeed
    && slotSectorCount first == 8 && slotSectorCount second == 8 && lba `mod` 8 == 0
    && slotFirstSector second == lba + 8 && slotFirstSector second + 8 <= sectors
    && sectors <= fromIntegral (maxBound :: Word32)) (Left "startup journal requires its pristine seed in two consecutive eight-sector allocations")
  let boot = journalBootSector card
  pure (StartupLayout (fromIntegral lba) (fromIntegral sectors) (crc32 boot) boot)

readSlot :: B.ByteString -> JournalSlot -> Either String B.ByteString
readSlot card slot = do
  unless (slotSectorCount slot == 8) (Left "the playback journal requires eight sectors per slot")
  let bytes = B.take slotBytes (B.drop (fromIntegral (slotFirstSector slot * 512)) card)
  unless (B.length bytes == slotBytes) (Left "the card prefix does not contain the entire journal slot")
  pure bytes

recoverJournal :: B.ByteString -> Either String JournalRecovery
recoverJournal card = do
  (a, b) <- readJournalSlots card
  first <- readSlot card a
  kind <- case filter ((== first) . seedSlot) [Playback, Startup] of
    [match] -> Right match
    _ -> Left "the telemetry journal seed is missing or changed"
  second <- readSlot card b
  pure (if second == emptySlot then SeedOnly else decode (slotFirstSector b + slotSectorCount b) kind second)

decode :: Word64 -> JournalKind -> B.ByteString -> JournalRecovery
decode slotEnd kind bytes
  | B.take 16 bytes /= header kind || w 16 /= 2 = PriorOnly
  | B.any (/= 0) (B.take (crcAt - payloadEnd) (B.drop payloadEnd bytes)) = PriorOnly
  | w crcAt /= crc32 (B.take crcAt bytes) = PriorOnly
  | w 20 == 0 = PriorOnly
  | otherwise = case kind of
      Playback
        | w 28 /= 0, w 32 /= 0, w 36 == 0, w 40 == 0, slotEnd <= fromIntegral (w 44) ->
            PlaybackComplete (PlaybackSample (w 20) (w 24) (w 28) (w 32) (w 36) (w 40) (w 44))
      Startup
        | w 28 == 0, w 32 == 0, slotEnd <= fromIntegral (w 36)
        , w 40 == 11, w 44 == 1, w 96 == 1
        , w 104 == 16, w 108 == 1, w 136 == 4, w 144 >= 2, w 144 <= 128 ->
            StartupComplete (StartupSample (w 20) (w 24) (w 36) (map w [40,44..100]) (map w [104,108..164]))
      _ -> PriorOnly
  where
    crcAt = slotBytes - 4
    w = wordAt bytes
    payloadEnd = case kind of Playback -> 48; Startup -> 168
