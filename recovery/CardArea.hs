-- | Our area on a card, sectors 64 to 127: behind a GUID table's sectors 1 to 33 and before the first partition, which
-- stock's format starts at 128 on cards from 268 MB. `//replacement/settings_file` reads and writes the settings slots.
module CardArea
  ( CardNumber, cardNumber, cardNumberText
  , Unit (..), unitFirst, slotBytes
  , withArea, readArea
  , SlotState (..), Slots (..), settingsSlots, unused, repair, outsideSettings
  ) where

import Control.Monad (guard, unless)
import Data.Bits (shiftL, shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.FixedImage.Record (crc32)

newtype CardNumber = CardNumber B.ByteString deriving (Eq, Show)

-- | Eight bytes that are not all zero.
cardNumber :: B.ByteString -> Either String CardNumber
cardNumber bytes
  | B.length bytes == 8 && B.any (/= 0) bytes = Right (CardNumber bytes)
  | otherwise = Left "a card number is eight bytes and not zero"

cardNumberText :: CardNumber -> String
cardNumberText (CardNumber bytes) = concatMap byte (B.unpack bytes)
  where byte value = replicate (2 - length (showHex value "")) '0' ++ showHex value ""

data Unit = SettingsA | SettingsB | JournalA | JournalB | Marker deriving (Eq, Show, Enum)

unitFirst :: Unit -> Word32
unitFirst unit = case unit of
  SettingsA -> 64
  JournalA -> 72
  Marker -> 88
  SettingsB -> 112
  JournalB -> 120

sectorBytes, payloadBytes, slotSectors, slotBytes, recordBytes :: Int
sectorBytes = 512
payloadBytes = sectorBytes - 8
slotSectors = 8
slotBytes = slotSectors * sectorBytes
recordBytes = slotSectors * payloadBytes

littleEndian :: Int -> Word32 -> B.ByteString
littleEndian count value = B.pack [fromIntegral (value `shiftR` (8 * i)) | i <- [0 .. count - 1]]

word32At :: B.ByteString -> Int -> Word32
word32At bytes at = sum [fromIntegral (B.index bytes (at + i)) `shiftL` (8 * i) | i <- [0 .. 3]]

padded :: Int -> B.ByteString -> B.ByteString
padded size bytes = bytes <> B.replicate (size - B.length bytes) 0

-- | A sector of UNIT with its tag.
tagged :: CardNumber -> Unit -> Int -> B.ByteString -> B.ByteString
tagged (CardNumber number) unit position payload = body <> littleEndian 4 (crc32 (seed <> body))
  where
    body = payload <> B.take 4 number
    seed = B.concat [number, littleEndian 4 (unitFirst unit + fromIntegral position), B.pack [fromIntegral (fromEnum unit), fromIntegral position]]

chunks :: Int -> B.ByteString -> [B.ByteString]
chunks size bytes = if B.null bytes then [] else B.take size bytes : chunks size (B.drop size bytes)

encodeSlot :: CardNumber -> Unit -> B.ByteString -> B.ByteString
encodeSlot number unit record = B.concat (zipWith (tagged number unit) [0 ..] (chunks payloadBytes record))

marker :: CardNumber -> B.ByteString
marker number@(CardNumber bytes) = tagged number Marker 0 (padded payloadBytes
  (B.concat (BC.pack "XM1AREA1" : bytes : [littleEndian 4 (unitFirst unit) | unit <- [SettingsA, SettingsB, JournalA, JournalB]])))

withRecordCrc :: B.ByteString -> B.ByteString
withRecordCrc body = body <> littleEndian 4 (crc32 body)

-- | A record of generation 0 that belongs to no body yet.
emptyRecord :: CardNumber -> B.ByteString
emptyRecord (CardNumber number) = withRecordCrc (padded (recordBytes - 4)
  (B.concat [BC.pack "XM1SET01", littleEndian 2 1, littleEndian 2 64, littleEndian 4 64, B.replicate 8 0, number]))

unitBytes :: B.ByteString -> Unit -> Int -> B.ByteString
unitBytes card unit size = B.take size (B.drop (fromIntegral (unitFirst unit) * sectorBytes) card)

put :: Unit -> B.ByteString -> B.ByteString -> B.ByteString
put unit bytes card = B.concat [B.take at card, bytes, B.drop (at + B.length bytes) card]
  where at = fromIntegral (unitFirst unit) * sectorBytes

-- | A card prefix with the marker and two empty settings slots in its area, which must be zero.
withArea :: CardNumber -> B.ByteString -> Either String B.ByteString
withArea number card = do
  unless (B.length card > 128 * sectorBytes && B.all (== 0) (B.take (64 * sectorBytes) (B.drop (64 * sectorBytes) card)))
    (Left "the card's area is not free")
  pure (foldr (\unit -> put unit (encodeSlot number unit (emptyRecord number))) (put Marker (marker number) card) [SettingsA, SettingsB])

-- | The number of a card with a whole marker.
readArea :: B.ByteString -> Maybe CardNumber
readArea card = do
  let sector = unitBytes card Marker sectorBytes
  number <- either (const Nothing) Just (cardNumber (B.take 8 (B.drop 8 sector)))
  guard (sector == marker number)
  pure number

data SlotState
  = Whole { slotGeneration :: Word32, slotRecord :: B.ByteString }
  | Torn -- ^ Every sector is ours, from more than one write.
  | Foreign -- ^ At least one sector is not ours.
  deriving (Eq, Show)

data Slots = Slots { slotA :: SlotState, slotB :: SlotState } deriving (Eq, Show)

settingsSlots :: CardNumber -> B.ByteString -> Slots
settingsSlots number card = Slots (state SettingsA) (state SettingsB)
  where
    state unit
      | encodeSlot number unit record /= bytes = Foreign
      | B.take 8 record == BC.pack "XM1SET01" && withRecordCrc (B.take (recordBytes - 4) record) == record = Whole (word32At record 16) record
      | otherwise = Torn
      where
        bytes = unitBytes card unit slotBytes
        record = B.concat (map (B.take payloadBytes) (chunks sectorBytes bytes))

-- | Both slots are as 'withArea' leaves them.
unused :: CardNumber -> Slots -> Bool
unused number slots = all (== Whole 0 (emptyRecord number)) [slotA slots, slotB slots]

-- | The unit to rewrite, and its bytes: the other slot's record in the place of one that is not whole.
repair :: CardNumber -> Slots -> Either String (Unit, B.ByteString)
repair number slots = case (slotA slots, slotB slots) of
  (Whole {}, Whole {}) -> Left "both settings slots are whole"
  (Whole _ record, _) -> Right (SettingsB, encodeSlot number SettingsB record)
  (_, Whole _ record) -> Right (SettingsA, encodeSlot number SettingsA record)
  _ -> Left "neither settings slot is whole"

-- | A card prefix without its settings slots.
outsideSettings :: B.ByteString -> B.ByteString
outsideSettings = put SettingsA zeros . put SettingsB zeros
  where zeros = B.replicate slotBytes 0
