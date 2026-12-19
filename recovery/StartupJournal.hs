{-# LANGUAGE OverloadedStrings #-}
module StartupJournal
  (StartupRecovery (..), StartupSlot (..), StartupGeneration (..), StartupRing (..)
  , startupJournal, startupSlots, startupRecoveryJson, loadJournalSites) where

import Control.Monad (forM, unless, when)
import Data.Aeson (FromJSON (..), ToJSON (..), Value, eitherDecodeStrict', object, withObject, (.:), (.=))
import Data.Aeson.Types (Pair)
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word16, Word32)
import Numeric (showHex)
import qualified Replacement.Trace.Decode as D
import Replacement.Trace.Layout (kindFromByte, parseRecord, recordBytes, recordKindByte)
import Replacement.FixedImage.Record (crc32)
import SdBootCard (JournalSlot, readJournalSlots, slotFirstSector)

slotBytes, crcAt, sampleEnd, recordsOffset :: Int
slotBytes = 4096
crcAt = slotBytes - 4
sampleEnd = 168
recordsOffset = sampleEnd + 32

seedTag, generationTag :: B.ByteString
seedTag = "XM1JNL01BOOTJ001"
generationTag = "XM1JNL01BOOTJ002"

wordAt :: B.ByteString -> Int -> Word32
wordAt bytes at = sum [fromIntegral (B.index bytes (at + i)) * 256 ^ i | i <- [0 .. 3 :: Int]]

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

data StartupRing = StartupRing
  { ringRecordBytes, ringCapacity, ringStored, ringDropped, ringForeign :: Word32
  , ringClockSource, ringClockHz, ringClockModulus :: Word32
  , ringEvents :: [Value]
  , ringRequests, ringRetained :: [(Word32, Word32, Word32, Word32)]
  , ringStack :: (Word32, Word32, Word32, Word32)
  }

data StartupGeneration = StartupGeneration
  { generationNumber, generationBuild, generationTick, generationCapacity :: Word32
  , generationReads :: [Word32]
  , generationRoot, generationApplication :: [Word32]
  , generationRing :: StartupRing
  }

data StartupSlot = SlotSeed | SlotEmpty | SlotGeneration StartupGeneration | SlotInvalid String

data StartupRecovery = StartupRecovery
  { recoveryStatus :: String, recoveryReason :: String, recoveryGeneration :: Word32
  , recoverySlotA, recoverySlotB :: StartupSlot
  , recoverySample :: Maybe StartupGeneration
  }

readSlot :: B.ByteString -> JournalSlot -> Either String B.ByteString
readSlot card slot = do
  let start = fromIntegral (slotFirstSector slot) * 512
      bytes = B.take slotBytes (B.drop start card)
  unless (B.length bytes == slotBytes) (Left "the card prefix does not contain the whole journal slot")
  pure bytes

validCrc :: B.ByteString -> Bool
validCrc bytes = wordAt bytes crcAt == crc32 (B.take crcAt bytes)

emptyPattern :: B.ByteString -> Bool
emptyPattern bytes = and [B.all (== fromIntegral (0xa0 + index)) (B.take 512 (B.drop (512 * index) bytes))
  | index <- [0 .. 7 :: Int]]

decodeSlot :: M.Map Word16 String -> B.ByteString -> StartupSlot
decodeSlot sites bytes
  | B.take 16 bytes == seedTag =
      if validCrc bytes && wordAt bytes 16 == 1 && B.all (== 0) (B.take (crcAt - 20) (B.drop 20 bytes))
        then SlotSeed else SlotInvalid "the seed slot's CRC, generation or body differs"
  | B.take 16 bytes == generationTag = case decodeGeneration sites bytes of
      Right generation -> SlotGeneration generation
      Left reason -> SlotInvalid reason
  | emptyPattern bytes = SlotEmpty
  | otherwise = SlotInvalid ("the tag " ++ show (B.take 16 bytes) ++ " is neither the seed nor BOOTJ002")

decodeGeneration :: M.Map Word16 String -> B.ByteString -> Either String StartupGeneration
decodeGeneration sites bytes = do
  let generation = wordAt bytes 16
      build = wordAt bytes 20
  unless (validCrc bytes) (Left "the generation's CRC differs")
  unless (generation == 2 || generation == 3) (Left ("generation " ++ show generation ++ " is neither 2 nor 3"))
  ring <- decodeRing sites bytes
  let readStatuses = [wordAt bytes 28, wordAt bytes 32]
      root = map (wordAt bytes) [40, 44 .. 100]
      application = map (wordAt bytes) [104, 108 .. 164]
  pure (StartupGeneration generation build (wordAt bytes 24) (wordAt bytes 36) readStatuses root application ring)

decodeRing :: M.Map Word16 String -> B.ByteString -> Either String StartupRing
decodeRing sites bytes = do
  let recordSize = wordAt bytes sampleEnd
      capacity = wordAt bytes (sampleEnd + 4)
      stored = wordAt bytes (sampleEnd + 8)
      dropped = wordAt bytes (sampleEnd + 12)
      foreignCount = wordAt bytes (sampleEnd + 16)
  unless (recordSize == fromIntegral recordBytes) (Left "the ring record size differs")
  unless (capacity > 0 && capacity <= 512) (Left "the ring capacity leaves the slot")
  unless (stored <= capacity) (Left "the ring stores more records than its capacity")
  let summary = recordsOffset + fromIntegral capacity * recordBytes
      summaryEnd = summary + 8 + 24 * 16 + 64 * 12
  unless (summaryEnd + 16 <= crcAt) (Left "the ring summary leaves the slot")
  let stack@(_, stackBytes, _, untouched) =
        (wordAt bytes summaryEnd, wordAt bytes (summaryEnd + 4), wordAt bytes (summaryEnd + 8), wordAt bytes (summaryEnd + 12))
  unless (untouched <= stackBytes) (Left "the stack's untouched bytes exceed its size")
  records <- forM [0 .. fromIntegral stored - 1 :: Int] $ \index -> do
    let record = parseRecord (B.take recordBytes (B.drop (recordsOffset + index * recordBytes) bytes))
    case kindFromByte (recordKindByte record) of
      Nothing -> Left ("record " ++ show index ++ " has unknown kind " ++ show (recordKindByte record))
      Just _ -> pure (index, record)
  let requestCount = fromIntegral (wordAt bytes summary)
      retainedCount = fromIntegral (wordAt bytes (summary + 4))
  unless (requestCount <= 24 && retainedCount <= 64) (Left "the ring summary counts leave their table")
  let resolution = D.emptyResolution { D.resolutionSites = sites }
      events = [toJSON (D.typedEvent resolution 0 "journal" (fromIntegral index) True record) | (index, record) <- records]
      requestAt = summary + 8
      retainedAt = requestAt + requestCount * 16
      requests = [(wordAt bytes (requestAt + 16 * index), wordAt bytes (requestAt + 16 * index + 4),
                   wordAt bytes (requestAt + 16 * index + 8), wordAt bytes (requestAt + 16 * index + 12))
                 | index <- [0 .. requestCount - 1]]
      retained = [(wordAt bytes (retainedAt + 12 * index), wordAt bytes (retainedAt + 12 * index + 4),
                   wordAt bytes (retainedAt + 12 * index + 8), 0) | index <- [0 .. retainedCount - 1]]
  pure (StartupRing recordSize capacity stored dropped foreignCount (wordAt bytes (sampleEnd + 20))
    (wordAt bytes (sampleEnd + 24)) (wordAt bytes (sampleEnd + 28)) events requests retained stack)

slotText :: String -> StartupSlot -> String
slotText label slot = label ++ " " ++ case slot of
  SlotSeed -> "is the seed"
  SlotEmpty -> "is the empty pattern"
  SlotGeneration generation -> "holds generation " ++ show (generationNumber generation)
  SlotInvalid reason -> "is invalid: " ++ reason

startupSlots :: M.Map Word16 String -> B.ByteString -> B.ByteString -> StartupRecovery
startupSlots sites first second = result
  where
    slotA = decodeSlot sites first
    slotB = decodeSlot sites second
    result = case (slotA, slotB) of
      (SlotSeed, SlotEmpty) -> known "seed" 1 Nothing
      (SlotSeed, SlotGeneration generation) | generationNumber generation == 2 -> known "attach-checkpoint" 2 (Just generation)
      (SlotGeneration generationA, SlotGeneration generationB) -> case (generationNumber generationA, generationNumber generationB) of
        (3, 2)
          | generationBuild generationA /= generationBuild generationB ->
              inconsistent "the slots' builds differ"
          | generationTick generationA < generationTick generationB ->
              inconsistent "generation 3's tick precedes generation 2's"
          | otherwise -> known "complete" 3 (Just generationA)
        _ -> inconsistent ("unexpected generations A=" ++ show (generationNumber generationA)
          ++ " B=" ++ show (generationNumber generationB))
      (SlotInvalid _, SlotGeneration generation) | generationNumber generation == 2 -> known "torn-final" 2 (Just generation)
      (SlotSeed, SlotInvalid _) -> known "newer-invalid" 1 Nothing
      _ -> inconsistent (slotText "A" slotA ++ "; " ++ slotText "B" slotB)
    known status generation sample = StartupRecovery status "" generation slotA slotB sample
    inconsistent reason = StartupRecovery "inconsistent" reason 0 slotA slotB Nothing

startupJournal :: M.Map Word16 String -> B.ByteString -> Either String StartupRecovery
startupJournal sites card = do
  (a, b) <- readJournalSlots card
  first <- readSlot card a
  second <- readSlot card b
  unless (B.take 16 first /= "XM1JNL01PLAYJ001") (Left "a playback journal")
  let j001Record bytes = B.take 16 bytes == seedTag && wordAt bytes 16 /= 1
  when (j001Record first || j001Record second) (Left "a J001 startup journal")
  pure (startupSlots sites first second)

startupRecoveryJson :: StartupRecovery -> Value
startupRecoveryJson recovery = object
  (["generation" .= recoveryGeneration recovery, "status" .= recoveryStatus recovery]
   ++ ["reason" .= recoveryReason recovery | not (null (recoveryReason recovery))]
   ++ ["slot_a" .= slotJson (recoverySlotA recovery), "slot_b" .= slotJson (recoverySlotB recovery)]
   ++ maybe [] generationJson (recoverySample recovery))

slotJson :: StartupSlot -> Value
slotJson slot = case slot of
  SlotSeed -> object ["status" .= ("seed" :: String), "generation" .= (1 :: Word32)]
  SlotEmpty -> object ["status" .= ("empty" :: String)]
  SlotGeneration generation -> object
    ["status" .= ("generation" :: String), "generation" .= generationNumber generation
    , "build" .= generationBuild generation, "tick" .= generationTick generation
    , "ring" .= ringJson (generationRing generation)]
  SlotInvalid reason -> object ["status" .= ("invalid" :: String), "reason" .= reason]

generationJson :: StartupGeneration -> [Pair]
generationJson generation =
  [ "build" .= generationBuild generation
  , "tick" .= generationTick generation
  , "capacity_sectors" .= generationCapacity generation
  , "statuses" .= case (generationNumber generation, generationReads generation) of
      (3, [verify, firstWrite]) -> object ["slot_b_verify_read" .= verify, "transaction_1_write" .= firstWrite]
      (_, [seedRead, slotBRead]) -> object ["slot_a_read" .= seedRead, "slot_b_read" .= slotBRead]
      (_, other) -> toJSON other
  , "root_receipt_words" .= generationRoot generation
  , "application_receipt_words" .= generationApplication generation
  , "ring" .= ringJson (generationRing generation)
  ]

ringJson :: StartupRing -> Value
ringJson ring = object
  ["record_bytes" .= ringRecordBytes ring, "capacity" .= ringCapacity ring
  , "stored" .= ringStored ring, "dropped" .= ringDropped ring, "foreign" .= ringForeign ring
  , "clock_source" .= hex (ringClockSource ring), "clock_hz" .= ringClockHz ring
  , "clock_modulus" .= ringClockModulus ring
  , "events" .= ringEvents ring
  , "requests" .= [object ["code" .= hex code, "entered" .= entered, "returned" .= returned, "last_residue" .= hex residue]
                  | (code, entered, returned, residue) <- ringRequests ring]
  , "retained" .= [object ["target" .= hex target, "calls" .= calls, "nonzero" .= nonzero]
                  | (target, calls, nonzero, _) <- ringRetained ring]
  , "task28_stack" .= let (base, size, fill, untouched) = ringStack ring in object
      ["base" .= hex base, "bytes" .= size, "fill" .= hex fill, "untouched_bytes" .= untouched
      , "high_water_bytes" .= (size - untouched)]]

data SiteRow = SiteRow Word16 String
instance FromJSON SiteRow where
  parseJSON = withObject "site" $ \o -> do
    text <- o .: "site"
    name <- o .: "name"
    case readsHex text of
      Just value | value <= 0xffff -> pure (SiteRow (fromIntegral value) name)
      _ -> fail ("site is not a 16-bit 0x number: " ++ text)

data SiteTable = SiteTable [SiteRow]
instance FromJSON SiteTable where
  parseJSON = withObject "site table" $ \o -> SiteTable <$> o .: "sites"

readsHex :: String -> Maybe Integer
readsHex ('0' : 'x' : digits) = case reads ("0x" ++ digits) of
  [(value, "")] -> Just value
  _ -> Nothing
readsHex _ = Nothing

loadJournalSites :: FilePath -> IO (M.Map Word16 String)
loadJournalSites path = do
  SiteTable rows <- either fail pure . eitherDecodeStrict' =<< B.readFile path
  pure (M.fromList [(site, name) | SiteRow site name <- rows])
