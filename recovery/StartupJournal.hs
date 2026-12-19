{-# LANGUAGE OverloadedStrings #-}
module StartupJournal
  (StartupRecovery (..), StartupSlot (..), StartupGeneration (..), StartupRing (..), StartupWrap (..)
  , startupJournal, startupSlots, startupRecoveryJson, loadJournalSites, generationSlot, statusName) where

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

slotBytes, crcAt, sampleEnd, traceOffset, traceWords, recordsOffset :: Int
slotBytes = 4096
crcAt = slotBytes - 4
sampleEnd = 168
traceOffset = sampleEnd
traceWords = 14
recordsOffset = traceOffset + traceWords * 4 + 32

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

-- | The wrapping ring's header and records, oldest first; @wrapFirst@ is the sequence number of its
-- first stored record, so the gap from the keep-first ring is explicit.
data StartupWrap = StartupWrap
  { wrapRecordBytes, wrapCapacity, wrapFirst, wrapWritten :: Word32
  , wrapEvents :: [(Integer, Value)]
  }

data StartupGeneration = StartupGeneration
  { generationNumber, generationBuild, generationTick, generationCapacity :: Word32
  , generationReads :: [Word32]
  , generationRoot, generationApplication :: [Word32]
  , generationTrace :: [Word32]
  , generationRing :: StartupRing
  , generationWrap :: StartupWrap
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
  unless (generation >= 2 && generation <= 7) (Left ("generation " ++ show generation ++ " is not a journal generation"))
  (ring, wrap) <- decodeRing sites bytes
  let readStatuses = [wordAt bytes 28, wordAt bytes 32]
      root = map (wordAt bytes) [40, 44 .. 100]
      application = map (wordAt bytes) [104, 108 .. 164]
      trace = map (wordAt bytes) [traceOffset, traceOffset + 4 .. traceOffset + 4 * (traceWords - 1)]
  pure (StartupGeneration generation build (wordAt bytes 24) (wordAt bytes 36) readStatuses root application trace ring wrap)

decodeRing :: M.Map Word16 String -> B.ByteString -> Either String (StartupRing, StartupWrap)
decodeRing sites bytes = do
  let ringHeader = traceOffset + traceWords * 4
      recordSize = wordAt bytes ringHeader
      capacity = wordAt bytes (ringHeader + 4)
      stored = wordAt bytes (ringHeader + 8)
      dropped = wordAt bytes (ringHeader + 12)
      foreignCount = wordAt bytes (ringHeader + 16)
      wrapOffset = recordsOffset + fromIntegral capacity * recordBytes
      wrapRecordSize = wordAt bytes wrapOffset
      wrapCapacity = wordAt bytes (wrapOffset + 4)
      wrapFirst = wordAt bytes (wrapOffset + 8)
      wrapWritten = wordAt bytes (wrapOffset + 12)
      summary = wrapOffset + 16 + fromIntegral wrapCapacity * recordBytes
      summaryEnd = summary + 8 + 24 * 16 + 64 * 12
  unless (recordSize == fromIntegral recordBytes) (Left "the ring record size differs")
  unless (capacity > 0 && capacity <= 512) (Left "the ring capacity leaves the slot")
  unless (stored <= capacity) (Left "the ring stores more records than its capacity")
  unless (wrapRecordSize == fromIntegral recordBytes) (Left "the wrapping ring's record size differs")
  unless (wrapCapacity > 0 && wrapCapacity <= 512) (Left "the wrapping ring's capacity leaves the slot")
  unless (wrapFirst <= wrapWritten && wrapWritten - wrapFirst <= wrapCapacity)
    (Left "the wrapping ring's first sequence or count leaves its capacity")
  unless (summaryEnd + 16 <= crcAt) (Left "the ring summary leaves the slot")
  let stack@(_, stackBytes, _, untouched) =
        (wordAt bytes summaryEnd, wordAt bytes (summaryEnd + 4), wordAt bytes (summaryEnd + 8), wordAt bytes (summaryEnd + 12))
  unless (untouched <= stackBytes) (Left "the stack's untouched bytes exceed its size")
  records <- forM [0 .. fromIntegral stored - 1 :: Int] $ \index -> do
    let record = parseRecord (B.take recordBytes (B.drop (recordsOffset + index * recordBytes) bytes))
    case kindFromByte (recordKindByte record) of
      Nothing -> Left ("record " ++ show index ++ " has unknown kind " ++ show (recordKindByte record))
      Just _ -> pure (index, record)
  let wrapStart = if wrapCapacity == 0 then 0 else wrapFirst `mod` wrapCapacity
      wrapCount = fromIntegral (wrapWritten - wrapFirst) :: Int
  wrapRecords <- forM [0 .. wrapCount - 1] $ \index -> do
    let slot = (wrapStart + fromIntegral index) `mod` wrapCapacity
        record = parseRecord (B.take recordBytes (B.drop (wrapOffset + 16 + fromIntegral slot * recordBytes) bytes))
    case kindFromByte (recordKindByte record) of
      Nothing -> Left ("wrapping record " ++ show index ++ " has unknown kind " ++ show (recordKindByte record))
      Just _ -> pure (wrapFirst + fromIntegral index, record)
  let requestCount = fromIntegral (wordAt bytes summary)
      retainedCount = fromIntegral (wordAt bytes (summary + 4))
  unless (requestCount <= 24 && retainedCount <= 64) (Left "the ring summary counts leave their table")
  let resolution = D.emptyResolution { D.resolutionSites = sites }
      events = [toJSON (D.typedEvent resolution 0 "journal" (fromIntegral index) True record) | (index, record) <- records]
      wrapEvents = [(fromIntegral index, toJSON (D.typedEvent resolution 0 "wrap" (fromIntegral index) True record))
        | (index, record) <- wrapRecords]
      requestAt = summary + 8
      retainedAt = requestAt + requestCount * 16
      requests = [(wordAt bytes (requestAt + 16 * index), wordAt bytes (requestAt + 16 * index + 4),
                   wordAt bytes (requestAt + 16 * index + 8), wordAt bytes (requestAt + 16 * index + 12))
                 | index <- [0 .. requestCount - 1]]
      retained = [(wordAt bytes (retainedAt + 12 * index), wordAt bytes (retainedAt + 12 * index + 4),
                   wordAt bytes (retainedAt + 12 * index + 8), 0) | index <- [0 .. retainedCount - 1]]
  pure (StartupRing recordSize capacity stored dropped foreignCount (wordAt bytes (ringHeader + 20))
    (wordAt bytes (ringHeader + 24)) (wordAt bytes (ringHeader + 28)) events requests retained stack,
    StartupWrap wrapRecordSize wrapCapacity wrapFirst wrapWritten wrapEvents)

slotText :: String -> StartupSlot -> String
slotText label slot = label ++ " " ++ case slot of
  SlotSeed -> "is the seed"
  SlotEmpty -> "is the empty pattern"
  SlotGeneration generation -> "holds generation " ++ show (generationNumber generation)
  SlotInvalid reason -> "is invalid: " ++ reason

-- | The slot generation @n@ is written to: even generations to B, odd to A.
generationSlot :: Word32 -> Char
generationSlot generation = if even generation then 'B' else 'A'

-- | The milestone a generation records.
statusName :: Word32 -> String
statusName 2 = "attach-checkpoint"
statusName 3 = "reattach-checkpoint"
statusName 4 = "capacity-checkpoint"
statusName 5 = "play-open-checkpoint"
statusName 6 = "play-close-checkpoint"
statusName 7 = "play-complete"
statusName generation = "generation-" ++ show generation

-- | The newest valid generation @n@ in its slot with @n-1@ valid in the other, or a torn newest
-- slot, or inconsistent.
startupSlots :: M.Map Word16 String -> B.ByteString -> B.ByteString -> StartupRecovery
startupSlots sites first second = result
  where
    slotA = decodeSlot sites first
    slotB = decodeSlot sites second
    result = case (slotA, slotB) of
      (SlotSeed, SlotEmpty) -> known "seed" 1 Nothing
      (SlotSeed, SlotGeneration generation) | generationNumber generation == 2 ->
        known (statusName 2) 2 (Just generation)
      (SlotGeneration a, SlotGeneration b) -> pair a b
      (SlotInvalid _, SlotGeneration generation) | generationSlot (generationNumber generation + 1) == 'A' ->
        known "torn" (generationNumber generation) (Just generation)
      (SlotGeneration generation, SlotInvalid _) | generationSlot (generationNumber generation + 1) == 'B' ->
        known "torn" (generationNumber generation) (Just generation)
      (SlotSeed, SlotInvalid _) -> known "newer-invalid" 1 Nothing
      _ -> inconsistent (slotText "A" slotA ++ "; " ++ slotText "B" slotB)
    pair a b
      | generationNumber b == generationNumber a + 1 && generationSlot (generationNumber b) == 'B' = ordered b a
      | generationNumber a == generationNumber b + 1 && generationSlot (generationNumber a) == 'A' = ordered a b
      | otherwise = inconsistent ("unexpected generations A=" ++ show (generationNumber a)
          ++ " B=" ++ show (generationNumber b))
    ordered newer older
      | generationBuild newer /= generationBuild older = inconsistent "the slots' builds differ"
      | generationTick newer < generationTick older = inconsistent "the newer generation's tick precedes the older's"
      | otherwise = known (statusName (generationNumber newer)) (generationNumber newer) (Just newer)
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
    , "ring" .= ringJson (generationRing generation)
    , "wrap" .= wrapJson (generationWrap generation)
    , "trace" .= traceJson (generationTrace generation)]
  SlotInvalid reason -> object ["status" .= ("invalid" :: String), "reason" .= reason]

generationJson :: StartupGeneration -> [Pair]
generationJson generation =
  [ "build" .= generationBuild generation
  , "tick" .= generationTick generation
  , "capacity_sectors" .= generationCapacity generation
  , "statuses" .= toJSON (generationReads generation)
  , "root_receipt_words" .= generationRoot generation
  , "application_receipt_words" .= generationApplication generation
  , "ring" .= ringJson (generationRing generation)
  , "wrap" .= wrapJson (generationWrap generation)
  , "trace" .= traceJson (generationTrace generation)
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

wrapJson :: StartupWrap -> Value
wrapJson wrap = object
  ["record_bytes" .= wrapRecordBytes wrap, "capacity" .= wrapCapacity wrap
  , "first" .= wrapFirst wrap, "written" .= wrapWritten wrap
  , "stored" .= (wrapWritten wrap - wrapFirst wrap), "events" .= map snd (wrapEvents wrap)]

traceJson :: [Word32] -> Value
traceJson words_ = case words_ of
  [c0committed, c0dropped, c0wrapped, c0panics, c0exceptions,
   c1committed, c1dropped, c1wrapped, c1panics, c1exceptions,
   jpegPending, magic, requestOverflow, retainedOverflow] -> object
    ["core0" .= coreJson c0committed c0dropped c0wrapped c0panics c0exceptions
    , "core1" .= coreJson c1committed c1dropped c1wrapped c1panics c1exceptions
    , "jpeg_pending" .= jpegPending, "magic" .= hex magic
    , "request_overflow" .= requestOverflow, "retained_overflow" .= retainedOverflow]
  _ -> object ["words" .= words_]
  where
    coreJson committed dropped wrapped panics exceptions = object
      ["committed" .= committed, "dropped" .= dropped, "wrapped" .= wrapped
      , "panics" .= panics, "exceptions" .= exceptions]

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
