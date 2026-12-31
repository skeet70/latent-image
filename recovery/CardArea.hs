-- | Our area on a card, sectors 64 to 127: behind a GUID table's sectors 1 to 33 and before the first partition, which
-- stock's format starts at 128 on cards from 268 MB. `//replacement/settings_file` reads and writes the settings slots,
-- `replacement/file_service/src/journal_writer.rs` the journal's.
module CardArea
  ( CardNumber, cardNumber, cardNumberText
  , Unit (..), unitFirst, slotBytes
  , areaIsFree, withArea, readArea
  , SlotState (..), Slots (..), settingsSlots, slotState, looksUsed, unused, repair, outsideArea
  , journalRecords, journalUnused
  ) where

import Control.Monad (guard, unless)
import Data.Bits (shiftL, shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import qualified Data.ByteString.Unsafe as BU
import Data.Word (Word32, Word8)
import Foreign.Ptr (Ptr, castPtr)
import Numeric (showHex)
import Replacement.FixedImage.Record (crc32)
import System.IO.Unsafe (unsafePerformIO)

foreign import ccall unsafe "xm1_leaves_the_area_free"
  c_leavesTheAreaFree :: Ptr Word8 -> IO Word8

-- | The firmware's own check that a card's partitions all start behind the area.
areaIsFree :: B.ByteString -> Bool
areaIsFree card = B.length card >= sectorBytes && unsafePerformIO (BU.unsafeUseAsCString card (fmap (/= 0) . c_leavesTheAreaFree . castPtr))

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

recordMagic :: B.ByteString
recordMagic = BC.pack "XM1SET01"

-- | A record of generation 0 that belongs to no body yet.
emptyRecord :: CardNumber -> B.ByteString
emptyRecord (CardNumber number) = withRecordCrc (padded (recordBytes - 4)
  (B.concat [recordMagic, littleEndian 2 1, littleEndian 2 64, littleEndian 4 64, B.replicate 8 0, number]))

unitBytes :: B.ByteString -> Unit -> Int -> B.ByteString
unitBytes card unit size = B.take size (B.drop (fromIntegral (unitFirst unit) * sectorBytes) card)

put :: Unit -> B.ByteString -> B.ByteString -> B.ByteString
put unit bytes card = B.concat [B.take at card, bytes, B.drop (at + B.length bytes) card]
  where at = fromIntegral (unitFirst unit) * sectorBytes

journalMagic, generationMagic :: B.ByteString
journalMagic = BC.pack "XM1JNL01BOOTJ001"
generationMagic = BC.pack "XM1JNL01BOOTJ004"

-- | A journal slot before its first generation (`xm1_trace_wire::journal::SEED_TAG`): 1 in slot A, 0 in slot B.
journalSeed :: Unit -> B.ByteString
journalSeed unit = withRecordCrc (padded (recordBytes - 4) (journalMagic <> littleEndian 4 (if unit == JournalA then 1 else 0)))

-- | A card prefix with the marker, two empty settings slots and two empty journal slots in its area, which must be zero.
withArea :: CardNumber -> B.ByteString -> Either String B.ByteString
withArea number card = do
  unless (areaIsFree card && B.length card > 128 * sectorBytes && B.all (== 0) (B.take (64 * sectorBytes) (B.drop (64 * sectorBytes) card)))
    (Left "the card's area is not free")
  let records = [(unit, emptyRecord number) | unit <- [SettingsA, SettingsB]] ++ [(unit, journalSeed unit) | unit <- [JournalA, JournalB]]
  pure (foldr (\(unit, record) -> put unit (encodeSlot number unit record)) (put Marker (marker number) card) records)

-- | The number of a card whose partitions leave the area free and whose marker is whole.
readArea :: B.ByteString -> Maybe CardNumber
readArea card = do
  guard (areaIsFree card)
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
  where state unit = slotState number unit (unitBytes card unit slotBytes)

-- | What a unit's bytes are; fewer than a slot's are foreign.
slotState :: CardNumber -> Unit -> B.ByteString -> SlotState
slotState number unit bytes = case ourRecord number unit bytes of
  Nothing -> Foreign
  Just record
    | B.take 8 record == recordMagic && withRecordCrc (B.take (recordBytes - 4) record) == record -> Whole (word32At record 16) record
    | otherwise -> Torn

-- | What a slot's sectors hold, if we wrote all of them for this place.
ourRecord :: CardNumber -> Unit -> B.ByteString -> Maybe B.ByteString
ourRecord number unit bytes = record <$ guard (B.length bytes == slotBytes && encodeSlot number unit record == bytes)
  where record = B.concat (map (B.take payloadBytes) (chunks sectorBytes bytes))

-- | The records of journal slot A and B; none for a slot with a sector that is not ours.
journalRecords :: CardNumber -> B.ByteString -> (Maybe B.ByteString, Maybe B.ByteString)
journalRecords number card = (record JournalA, record JournalB)
  where record unit = ourRecord number unit (unitBytes card unit slotBytes)

-- | Both journal slots are as 'withArea' leaves them.
journalUnused :: CardNumber -> B.ByteString -> Bool
journalUnused number card = journalRecords number card == (Just (journalSeed JournalA), Just (journalSeed JournalB))

-- | Whether a settings slot, and whether a journal slot, starts like a record of a write, whatever the marker and the
-- tags say.
looksUsed :: B.ByteString -> (Bool, Bool)
looksUsed card = (any settings [SettingsA, SettingsB], any journal [JournalA, JournalB])
  where
    first unit = unitBytes card unit sectorBytes
    settings unit = let slot = first unit in B.length slot == sectorBytes && B.take 8 slot == recordMagic && word32At slot 16 /= 0
    journal unit = B.take 16 (first unit) == generationMagic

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

-- | A card prefix with the marker and the four slots blanked.
outsideArea :: B.ByteString -> B.ByteString
outsideArea card = put Marker (B.replicate sectorBytes 0) (foldr (`put` B.replicate slotBytes 0) card [SettingsA, SettingsB, JournalA, JournalB])
