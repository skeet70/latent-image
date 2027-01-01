{-# LANGUAGE OverloadedStrings #-}
module StartupJournal
  (StartupRecovery (..), StartupSlot (..), StartupGeneration (..), StartupRing (..), StartupWrap (..)
  , startupJournal, startupAreaJournal, AreaCopy (..), areaCopies, CopyCheck (..), recordedCopies, copyCheck, startupSlots, startupRecoveryJson, loadJournalSites, generationSlot, statusName) where

import Control.Monad (forM, unless, when)
import Data.Aeson (FromJSON (..), Result (..), ToJSON (..), Value (..), eitherDecodeStrict', fromJSON, object, withObject, (.:), (.=))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Pair)
import Data.Bits (shiftR, testBit, (.&.))
import Data.Int (Int32, Int8)
import Data.Maybe (fromMaybe, isJust, listToMaybe)
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word16, Word32)
import JournalTable (Page (..), PageRows (..), catalog, copies, pagePresent, pageWord, splitRows)
import Numeric (showHex)
import qualified Replacement.Witness.HelperCheck as C
import qualified Replacement.Witness.LockHolder as H
import Replacement.Witness.StartStatus (startOf, startRequests)
import qualified Replacement.Trace.Decode as D
import Replacement.Trace.Layout (kindFromByte, parseRecord, recordBytes, recordKindByte)
import Replacement.FixedImage.Record (crc32)
import SdBootCard (JournalSlot, readJournalSlots, slotFirstSector)

slotBytes, sampleEnd, traceOffset, traceWords, recordsOffset :: Int
slotBytes = 4096
sampleEnd = 168
traceOffset = sampleEnd
traceWords = 14
recordsOffset = traceOffset + traceWords * 4 + 32

seedTag, generationTag :: B.ByteString
seedTag = "XM1JNL01BOOTJ001"
generationTag = "XM1JNL01BOOTJ003"

-- | What differs between a record in `xm1trace.bin` and one in the card area (`xm1_trace_wire::journal`).
data Format = Format { formatTag :: B.ByteString, formatBytes, formatRequests :: Int }

inFile, inArea :: Format
inFile = Format generationTag slotBytes 24
inArea = Format "XM1JNL01BOOTJ004" 4032 20

formatCrcAt :: Format -> Int
formatCrcAt format = formatBytes format - 4

-- | The startup-state block (`xm1_trace_wire::journal::state`), right after Task 28's stack field, runs to the
-- CRC. In an STB1 block the S3 layout holds 0x314 bytes of it; K1's adds the timer fields at 0x314..0x370, K2's the
-- queue fields at 0x370..0x3c0, K3's the semaphore fields at 0x3c0..0x474, K4's the flag fields at 0x474..0x4e0, K5's
-- the helper fields at 0x4e0..0x540, K6's the own-first fields at 0x540..0x568, K7a's the task-service fields at
-- 0x568..0x5d4. An STB2 block keeps the fields below 0x370, holds the sampled queue, semaphore and critical words at
-- 0x370..0x400 and the skipped-row count at 0x400, and copies the counter pages' words in table rows from 0x404.
stateRowsAt :: Int
stateRowsAt = 0x404

stateTableMagic :: Word32
stateTableMagic = 0x32425453

stateMinimumBytes, timerStateBytes, queueStateBytes, semaphoreStateBytes, flagStateBytes, helperStateBytes, ownFirstStateBytes, taskStateBytes :: Int
stateMinimumBytes = 0x314
timerStateBytes = 0x370
queueStateBytes = 0x3c0
semaphoreStateBytes = 0x474
flagStateBytes = 0x4e0
helperStateBytes = 0x540
ownFirstStateBytes = 0x568
taskStateBytes = 0x5d4

-- | The settled record's done word for settled sample n (1, 2, 3): "C1R2", "C1R3", "C1R4"
-- (`xm1_trace_wire::core1_regions`), or Nothing.
core1SettledSample :: Word32 -> Maybe Word32
core1SettledSample done = lookup done [(0x32523143, 1), (0x33523143, 2), (0x34523143, 3)]

-- | The settled core-1 record's 27 sampled words as reports/core1-mpu-regions.md predicts them for the body, after its
-- done word: RGNR 7 (the last select, image 4's region-7 clear), the MPUIR word 0 (the passenger does not read it),
-- then DRBAR, DRSR and DRACR of regions 0-4 from boot record 2's setter 0x119e4 and regions 5-7 cleared by image 4's
-- 0x61c724.
core1PredictedWords :: [Word32]
core1PredictedWords =
  [ 7, 0
  , 0x00000000, 0x3b, 0x303, 0x40000000, 0x3b, 0x30c, 0x80000000, 0x3d, 0x305, 0xfff00000, 0x17, 0x30c
  , 0xffff0000, 0x1f, 0x303, 0, 0, 0, 0, 0, 0, 0, 0, 0 ]

-- | CRC32 of a done word followed by 'core1PredictedWords', as little-endian bytes.
core1PredictedCrc :: Word32 -> Word32
core1PredictedCrc done = crc32 (B.pack [fromIntegral (word `shiftR` (8 * i)) | word <- done : core1PredictedWords, i <- [0 .. 3]])

-- | `xm1_trace_wire::lifecycle_progress::COUNTERS`.
lifecycleCounters :: [String]
lifecycleCounters =
  [ "terminate-refused", "terminate-terminated", "terminate-abandoned"
  , "priority-refused", "priority-lost", "priority-running", "priority-ready", "priority-waiting", "priority-fifo"
  , "priority-ordered", "priority-deferred"
  , "timed-sleep-consumed", "timed-sleep-expired", "timed-sleep-armed"
  , "release-refused", "release-released", "release-abandoned"
  , "handler-release-refused", "handler-release-released", "handler-release-abandoned"
  , "delay-armed", "timeout-object", "timeout-sleep", "timeout-abandoned", "delay-elapsed" ]

-- | `xm1_trace_wire::scheduler_progress::COUNTERS`.
schedulerCounters :: [String]
schedulerCounters =
  [ "insert-kept", "insert-selected", "insert-lost", "insert-demoted"
  , "remove-kept", "remove-next", "remove-found", "remove-idle"
  , "reset", "prepare-kept", "prepare-selected", "requeue"
  , "rotate-short", "rotate-kept", "rotate-selected" ]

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

-- | The wrapping ring's header and records; @wrapFirst@ is the sequence number of its first stored
-- record, so the gap from the keep-first ring is explicit.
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
  , generationState :: [Word32]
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

validCrc :: Format -> B.ByteString -> Bool
validCrc format bytes = wordAt bytes crcAt == crc32 (B.take crcAt bytes)
  where crcAt = formatCrcAt format

emptyPattern :: B.ByteString -> Bool
emptyPattern bytes = and [B.all (== fromIntegral (0xa0 + index)) (B.take 512 (B.drop (512 * index) bytes))
  | index <- [0 .. 7 :: Int]]

decodeSlot :: Format -> M.Map Word16 String -> B.ByteString -> StartupSlot
decodeSlot format sites bytes
  | B.take 16 bytes == seedTag = case wordAt bytes 16 of
      _ | not (validCrc format bytes && B.all (== 0) (B.take (formatCrcAt format - 20) (B.drop 20 bytes))) -> seedDiffers
      1 -> SlotSeed
      0 | formatTag format /= generationTag -> SlotEmpty
      _ -> seedDiffers
  | B.take 16 bytes == formatTag format = case decodeGeneration format sites bytes of
      Right generation -> SlotGeneration generation
      Left reason -> SlotInvalid reason
  | emptyPattern bytes = SlotEmpty
  | otherwise = SlotInvalid ("the tag " ++ show (B.take 16 bytes) ++ " is neither the seed nor " ++ map (toEnum . fromEnum) (B.unpack (B.drop 8 (formatTag format))))
  where seedDiffers = SlotInvalid "the seed slot's CRC, generation or body differs"

decodeGeneration :: Format -> M.Map Word16 String -> B.ByteString -> Either String StartupGeneration
decodeGeneration format sites bytes = do
  let crcAt = formatCrcAt format
      generation = wordAt bytes 16
      build = wordAt bytes 20
  unless (validCrc format bytes) (Left "the generation's CRC differs")
  unless (generation >= 2 && generation <= 5) (Left ("generation " ++ show generation ++ " is not a journal generation"))
  (ring, wrap, stateAt) <- decodeRing format sites bytes
  unless (stateAt + stateMinimumBytes <= crcAt && wordAt bytes stateAt `elem` [0x31425453, stateTableMagic])
    (Left "the startup-state block is absent or leaves the slot")
  let readStatuses = [wordAt bytes 28, wordAt bytes 32]
      root = map (wordAt bytes) [40, 44 .. 100]
      application = map (wordAt bytes) [104, 108 .. 164]
      trace = map (wordAt bytes) [traceOffset, traceOffset + 4 .. traceOffset + 4 * (traceWords - 1)]
  pure (StartupGeneration generation build (wordAt bytes 24) (wordAt bytes 36) readStatuses root application trace ring wrap
    (map (wordAt bytes) [stateAt, stateAt + 4 .. crcAt - 4]))

decodeRing :: Format -> M.Map Word16 String -> B.ByteString -> Either String (StartupRing, StartupWrap, Int)
decodeRing format sites bytes = do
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
      summaryEnd = summary + 8 + formatRequests format * 16 + 64 * 12
  unless (recordSize == fromIntegral recordBytes) (Left "the ring record size differs")
  unless (capacity > 0 && capacity <= 512) (Left "the ring capacity leaves the slot")
  unless (stored <= capacity) (Left "the ring stores more records than its capacity")
  unless (wrapRecordSize == fromIntegral recordBytes) (Left "the wrapping ring's record size differs")
  unless (wrapCapacity > 0 && wrapCapacity <= 512) (Left "the wrapping ring's capacity leaves the slot")
  unless (wrapFirst <= wrapWritten && wrapWritten - wrapFirst <= wrapCapacity)
    (Left "the wrapping ring's first sequence or count leaves its capacity")
  unless (summaryEnd + 16 <= formatCrcAt format) (Left "the ring summary leaves the slot")
  let stack@(_, stackBytes, _, untouched) =
        (wordAt bytes summaryEnd, wordAt bytes (summaryEnd + 4), wordAt bytes (summaryEnd + 8), wordAt bytes (summaryEnd + 12))
  unless (untouched <= stackBytes) (Left "the stack's untouched bytes exceed its size")
  records <- forM [0 .. fromIntegral stored - 1 :: Int] $ \index -> do
    let record = parseRecord (B.take recordBytes (B.drop (recordsOffset + index * recordBytes) bytes))
    case kindFromByte (recordKindByte record) of
      Nothing -> Left ("record " ++ show index ++ " has unknown kind " ++ show (recordKindByte record))
      Just _ -> pure (index, record)
  let wrapCount = fromIntegral (wrapWritten - wrapFirst) :: Int
  wrapRecords <- forM [0 .. wrapCount - 1] $ \index -> do
    let record = parseRecord (B.take recordBytes (B.drop (wrapOffset + 16 + index * recordBytes) bytes))
    case kindFromByte (recordKindByte record) of
      Nothing -> Left ("wrapping record " ++ show index ++ " has unknown kind " ++ show (recordKindByte record))
      Just _ -> pure (wrapFirst + fromIntegral index, record)
  let requestCount = fromIntegral (wordAt bytes summary)
      retainedCount = fromIntegral (wordAt bytes (summary + 4))
  unless (requestCount <= formatRequests format && retainedCount <= 64) (Left "the ring summary counts leave their table")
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
    StartupWrap wrapRecordSize wrapCapacity wrapFirst wrapWritten wrapEvents, summaryEnd + 16)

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
statusName 3 = "capacity-checkpoint"
statusName 4 = "play-open-checkpoint"
statusName 5 = "play-complete"
statusName generation = "generation-" ++ show generation

-- | The newest valid generation @n@ in its slot with @n-1@ valid in the other, or a torn newest
-- slot, or inconsistent.
startupSlots :: M.Map Word16 String -> B.ByteString -> B.ByteString -> StartupRecovery
startupSlots sites first second = recoverSlots (decodeSlot inFile sites first) (decodeSlot inFile sites second)

-- | The journal in the card area, from its slots' records ('CardArea.journalRecords').
startupAreaJournal :: M.Map Word16 String -> (Maybe B.ByteString, Maybe B.ByteString) -> StartupRecovery
startupAreaJournal sites (first, second) = recoverSlots (slot first) (slot second)
  where slot = maybe (SlotInvalid "a sector is not ours") (decodeSlot inArea sites)

-- | How a slot in the card area stands to the file's: images from the journal's copy on write each generation to both.
data AreaCopy = CopyEqual | CopyMissing | CopyDiffers | CopyForeign deriving (Eq, Show)

-- | The slots' copies, A then B, from the file's slots and the area's records.
areaCopies :: (B.ByteString, B.ByteString) -> (Maybe B.ByteString, Maybe B.ByteString) -> [AreaCopy]
areaCopies (fileA, fileB) (areaA, areaB) = [copyOf 1 fileA areaA, copyOf 0 fileB areaB]
  where
    copyOf word file record = case record of
      Nothing -> CopyForeign
      Just bytes
        | B.take 16 file /= generationTag -> if bytes == seedOf word then CopyEqual else CopyDiffers
        | bytes == areaRecordOf file -> CopyEqual
        | bytes == seedOf word -> CopyMissing
        | otherwise -> CopyDiffers
    seedOf word = sealed (seedTag <> B.singleton word <> B.replicate (formatCrcAt inArea - 17) 0)

-- | What the newest record says of the copies before it: the generations written, and the one that ended them with its cause.
recordedCopies :: StartupGeneration -> Maybe ([Word32], Maybe (Word32, String))
recordedCopies newest = case stateJson (generationState newest) of
  Object state | Just (Object record) <- KM.lookup "journal_copies" state -> do
    written <- field "written" record
    ended <- field "ended_at" record
    cause <- field "ended_by" record
    pure (written, (\n -> (n, cause)) <$> ended)
  _ -> Nothing
  where
    field name record = KM.lookup name record >>= \value -> case fromJSON value of { Success one -> Just one; Error _ -> Nothing }

-- | A generation up to the newest, what the newest record says of its copy, and what the area holds of it.
data CopyCheck = CopyCheck { checkedGeneration :: Word32, checkedRecord, checkedSectors :: String } deriving (Eq, Show)

instance ToJSON CopyCheck where
  toJSON check = object ["generation" .= checkedGeneration check, "recorded" .= checkedRecord check, "sectors" .= checkedSectors check]

-- | From the file's journal, the area's, and the slots' copies. The newest generation's own copy is made after its record.
copyCheck :: ([Word32], Maybe (Word32, String)) -> Word32 -> StartupRecovery -> StartupRecovery -> [AreaCopy] -> [CopyCheck]
copyCheck (written, ended) newest file area copies' = [CopyCheck n (recorded n) (sectors n) | n <- [2 .. newest]]
  where
    recorded n
      | n == newest = "not in the record"
      | n `elem` written = "written"
      | Just (at, cause) <- ended, at == n = cause
      | otherwise = "not tried"
    sectors n = case slotOf n area of
      SlotInvalid _ -> "unreadable"
      SlotGeneration held
        | generationNumber held > n -> "overwritten"
        | generationNumber held == n, not (fileHolds n) || copies' !! (if even n then 1 else 0) == CopyEqual -> "equal"
      _ -> "differs"
    fileHolds n = case slotOf n file of { SlotGeneration held -> generationNumber held == n; _ -> False }
    slotOf n = if even n then recoverySlotB else recoverySlotA

-- | The record the camera derives for the area: the file's without the summary's last bytes.
areaRecordOf :: B.ByteString -> B.ByteString
areaRecordOf file = sealed (formatTag inArea <> B.drop 16 (B.take gapAt file) <> B.take (slotBytes - 4 - gapEnd) (B.drop gapEnd file))
  where
    gapEnd = recordsOffset + 52 * recordBytes + 16 + 7 * recordBytes + 8 + formatRequests inFile * 16 + 64 * 12
    gapAt = gapEnd - (formatBytes inFile - formatBytes inArea)

sealed :: B.ByteString -> B.ByteString
sealed body = body <> B.pack [fromIntegral (crc32 body `shiftR` (8 * i)) | i <- [0 .. 3]]

recoverSlots :: StartupSlot -> StartupSlot -> StartupRecovery
recoverSlots slotA slotB = result
  where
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
    , "trace" .= traceJson (generationTrace generation)
    , "state" .= stateJson (generationState generation)]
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
  , "state" .= stateJson (generationState generation)
  ]

-- | The startup-state block's fields by their `journal::state` offsets.
stateJson :: [Word32] -> Value
stateJson block = object (
  [ "tick" .= at 0x004
  , "gate" .= object
      [ "channel_states" .= [half (0x008 + 2 * m) | m <- [0 .. 5]]
      , "completion_mask" .= hex (at 0x014), "channel_three_result" .= hex (at 0x018), "startup_mode" .= hex (at 0x01c)
      , "last_message_type_0x957084" .= hex (at 0x020), "stage_word_0x95709c" .= hex (at 0x024) ]
  , "tasks" .= [taskJson (0x028 + 24 * row) | row <- [0 .. 6]]
  , "heap" .= object ["arena_base" .= hex (at 0x0d0), "arena_end" .= hex (at 0x0d4), "highest_written" .= hex (at 0x0d8)]
  , "panel_actor" .= object (zip ["+0x14", "+0x18", "+0x1c", "+0x28", "+0x48", "+0x1cc", "+0x1d0"] [toJSON (hex (at (0x0dc + 4 * i))) | i <- [0 .. 6]])
  , "panel_state_0x96bd74" .= range 0x0f8 11
  , "scanout_runtime" .= [object (zip ["+0x00", "+0x04", "+0x08", "+0x0c", "+0x14", "+0x54"] [toJSON (hex (at (0x124 + 24 * e + 4 * i))) | i <- [0 .. 5]]) | e <- [0, 1]]
  , "timing" .= object (zip ["0x942a04", "0x942a08", "0x942a10", "0x942a14", "0x942a4c"] [toJSON (hex (at (0x154 + 4 * i))) | i <- [0 .. 4]])
  , "irq_cells_0x917ed0" .= range 0x168 5
  , "options_0x916610" .= hex (at 0x17c)
  , "scanout_control_0xfff6e000" .= if at 0x150 .&. 0xff /= 0 then toJSON (hex (at 0x180)) else toJSON ("not sampled" :: String)
  , "fifo_guard_slow_path" .= object ["core0" .= at 0x184, "core1" .= at 0x188]
  , "engine_selection" .= object ["0x955b08" .= hex (at 0x2e8), "0x955b20" .= hex (at 0x2ec)]
  , "stacks" .= object (
      [ "core" .= at 0x2f0
      , "irq_lowest_touched_since_paint" .= hex (at 0x2f4) ]
      ++ if at 0x2f8 == maxBound
        then ["painted" .= ("at the start" :: String), "overflow" .= (at 0x2f4 == 0x70000800), "fault_stacks_lowest_touched" .= hex (at 0x2fc)]
        else ["painted_tick" .= at 0x2f8, "fiq_sys_0x70000c00_lowest_nonzero" .= hex (at 0x2fc)])
  , "frame_record" .= object
      [ "last_sequence" .= at 0x300, "acknowledged_sequence" .= at 0x304, "owned_frames" .= at 0x308
      , "wait_failures" .= at 0x30c, "drain" .= at 0x310 ]
  , "progress" .= progressJson ]
  ++ ["timer" .= timerJson | length block >= timerStateBytes `div` 4]
  ++ ["card_reads" .= cardReadsJson | length block >= timerStateBytes `div` 4]
  ++ ["queue" .= queueJson | holds queueStateBytes]
  ++ ["semaphore" .= semaphoreJson | holds semaphoreStateBytes]
  ++ ["flag" .= flagJson | holds flagStateBytes]
  ++ ["helper" .= helperJson | holds helperStateBytes]
  ++ ["own_first" .= (if table && null (inTable "own_first") then absent else ownFirstJson) | holds ownFirstStateBytes]
  ++ ["task_services" .= taskServicesJson | holds taskStateBytes]
  ++ ["journal_rows" .= rowsJson | table]
  ++ ["exception_words" .= exceptionJson (rowsWords p) | p <- inTable "exception_words"]
  ++ ["core1_regions" .= core1Json | _ <- inTable "core1_regions"]
  ++ ["lifecycle" .= lifecycleJson p | p <- inTable "lifecycle"]
  ++ ["cyclic" .= cyclicJson p | p <- inTable "cyclic"]
  ++ ["witness" .= witnessJson p | p <- inTable "witness"]
  ++ ["task_records" .= taskRecordsJson p | p <- inTable "task_records"]
  ++ ["scheduler" .= schedulerJson p | p <- inTable "scheduler"]
  ++ ["dispatch" .= dispatchJson p | p <- inTable "dispatch"]
  ++ ["guard" .= guardJson (pageWord p 0) (pageWord p 4) | p <- inTable "guard"]
  ++ ["guard_requests" .= object (["backup" .= pageWord p 0] ++ ["backup_expected" .= startRequests (startOf (pageWord s 0)) | s <- inTable "start_status"]) | p <- inTable "guard_requests"]
  ++ ["start_status" .= hex (pageWord p 0) | p <- inTable "start_status"]
  ++ ["journal_copies" .= copiesJson (pageWord p 0) (pageWord p 4) | p <- inTable "journal_copies"]
  ++ ["vectors" .= vectorsJson (pageWord p) | p <- inTable "vectors"]
  ++ ["helper_check" .= absent | table, null (inTable "helper_check")]
  ++ [field | p <- inTable "helper_check", let word = C.checkWord (pageWord p 0), field <-
       [ "helper_check" .= object ["core0" .= checkHalf (C.checkCore0 word), "core1" .= checkHalf (C.checkCore1 word)]
       , "thumb_probe" .= maybe ("not run" :: String) (\passed -> if passed then "passed" else "failed") (C.checkThumb word) ]])
  where
    at :: Int -> Word32
    at offset = if offset `div` 4 < length block then block !! (offset `div` 4) else 0
    table = at 0 == stateTableMagic
    -- The row's words may still be in the camera's memory.
    absent = toJSON ("not in the journal" :: String)
    holds bytes = table || length block >= bytes `div` 4
    (gateChannelsAt, lastErrorAt, namedAt, gateWaitsAt, criticalAt) =
      if table then (0x370, 0x378, 0x37c, 0x39c, 0x3ec) else (0x3b0, 0x3b8, 0x400, 0x420, 0x550)
    (groups, pageRows) = splitRows (drop (stateRowsAt `div` 4) block)
    -- A page's words in the span order of its first catalog group, from the table rows or from their STB1 offsets. The
    -- magic's place holds the magic when the page is present, whether or not the group copies it.
    pageOf name legacy = if table then map (firstWord (groupOf name)) (concat [[start, start + 4 .. start + bytes - 4] |
        (start, bytes) <- concatMap pageSpans (take 1 [page | page <- catalog, pageName page == name])]) else legacy
    firstWord rows offset
      | offset == 0 && pageMagic (rowsPage rows) /= 0 = if pagePresent rows then pageMagic (rowsPage rows) else 0
      | otherwise = pageWord rows offset
    -- The page's group in the table, else its first group.
    groupOf name = let mine = [p | p <- pageRows, pageName (rowsPage p) == name] in
      fromMaybe (error ("no journal group " ++ name)) (listToMaybe ([p | p <- mine, rowsInTable p] ++ mine))
    buildOf name build = ["build" .= build | not table || not (rowsInTable (groupOf name)) || copies (groupOf name) 4]
    words' offset count = [at (offset + 4 * i) | i <- [0 .. count - 1]]
    nth list index = if index < length list then list !! index else 0
    queueWords = pageOf "queue" (at 0x3bc : words' 0x370 16)
    semaphoreWords = pageOf "semaphore" (at 0x470 : words' 0x3c0 16)
    flagWords = pageOf "flag" (at 0x4dc : words' 0x474 14 ++ words' 0x4ac 12)
    helperWords = pageOf "helper" (at 0x53c : words' 0x4e0 13 ++ words' 0x514 10)
    ownFirstWords = pageOf "own_first" (at 0x564 : words' 0x540 4)
    taskWords = pageOf "task_services" (words' 0x568 27)
    inTable name = [p | table, p <- pageRows, rowsInTable p, pageName (rowsPage p) == name]
    -- Domain A's VFP owner (all ones while no task has trapped), then the A and B exception-record class words.
    exceptionJson words_ = object
      [ "vfp_owner_a" .= hex (nth words_ 0), "vfp_never_trapped_a" .= (nth words_ 0 == 0xffffffff)
      , "exception_class_a" .= hex (nth words_ 1), "exception_class_b" .= hex (nth words_ 2) ]
    -- K7b's `LAST` (counter index, task slot, low 14 bits of the value), its 25 counts and `OTHER`.
    lifecycleJson p = let last' = pageWord p 0x08 in object (
      [ "page" .= pagePresent p
      , "last_counter" .= nameOf lifecycleCounters (last' .&. 0x1f), "last_slot" .= (((last' `shiftR` 5) .&. 0x1fff) `div` 56 + 1)
      , "last_value" .= (last' `shiftR` 18)
      , "counts" .= object [K.fromString name .= pageWord p (0x10 + 4 * i) | (i, name) <- zip [0 ..] (lifecycleCounters ++ ["other"])] ]
      ++ ["build" .= pageWord p 0x04 | copies p 0x04])
    nameOf names index = if fromIntegral index < length names then names !! fromIntegral index else "other"
    -- K8's call bytes (create, delete, start, stop), expiries of slots without a row and control count.
    cyclicJson p = let calls = pageWord p 0x08 in object (
      [ "page" .= pagePresent p, "creates" .= (calls .&. 0xff), "deletes" .= ((calls `shiftR` 8) .&. 0xff)
      , "starts" .= ((calls `shiftR` 16) .&. 0xff), "stops" .= (calls `shiftR` 24), "other_expiries" .= pageWord p 0x0c ]
      ++ ["control" .= pageWord p 0x80 | copies p 0x80])
    -- Witness core 0's lamp store count, trigger bits (played, armed, due, fired), the diagnostic stream word read at
    -- the arm, and per bounded-spin site its longest wait: the lock word's low 24 bits as last seen held, the wait in
    -- tick-timer wraps above them, 255 once the wait reached the lamp code. Then the ticks that read another global-lock tag
    -- than core 0's (saturating at 255) and the last such word, the ticks whose active slot named another line than 32,
    -- and on nested ticks the priorities seen active and the deepest nesting.
    witnessJson p = let trigger = pageWord p 0x38 in object (
      [ "block" .= pagePresent p, "lamp_stores" .= pageWord p 0x1c, "trigger" .= hex trigger
      , "played" .= testBit trigger 0, "armed" .= testBit trigger 1, "due" .= testBit trigger 2, "fired" .= testBit trigger 3
      , "diagnostic_at_arm" .= hex (pageWord p 0x44) ]
      ++ ["longest_waits" .= object [name .= object ["wraps" .= (row `shiftR` 24), "holder" .= waitHolder i (row .&. 0xffffff), "expired" .= (row `shiftR` 24 == 255)]
           | (i, name) <- zip [0 ..] ["irq_vector", "critical_pair", "scheduler_acquire"], let row = pageWord p (0x80 + 4 * i)] | copies p 0x80]
      ++ [field | copies p 0x8c, field <-
           [ "foreign_tag" .= object ["ticks" .= (pageWord p 0x8c `shiftR` 24), "last" .= hex (pageWord p 0x8c .&. 0xffffff)]
           , "misattributed_ticks" .= pageWord p 0x90
           , "nested_ticks" .= object ["priorities" .= [priority | priority <- [0 .. 15 :: Int], testBit (pageWord p 0x94) priority], "deepest" .= (pageWord p 0x94 `shiftR` 16)] ]])
    -- The two global-lock sites hold a tag, the scheduler site a lock value.
    waitHolder i word = if i == (2 :: Word32) then H.holderText (H.lockHolder word) else hex word
    -- One core's half of the runtime-helper check's word. Core 1's covers the loaders' helpers alone.
    checkHalf core
      | not (C.halfStarted core) = object ["outcome" .= ("not run" :: String)]
      | not (C.halfEnded core) = object ["outcome" .= ("did not end" :: String), "stopped_in" .= C.helperName (C.halfHelper core)]
      | C.halfFailures core == 0 = object ["outcome" .= ("passed" :: String)]
      | otherwise = object ["outcome" .= ("failed" :: String), "first_failed" .= C.helperName (C.halfHelper core), "failed_helpers" .= C.halfFailures core]
    -- `guard_progress`: the last refused entry and field, then the refusals, saturating at 255, over the core and the
    -- return address of the last refused caller.
    guardJson entry word = object
      [ "last_entry" .= (if entry == 0 then Nothing else Just (entry `shiftR` 24 - 1)), "last_field" .= hex (entry .&. 0xffffff), "refusals" .= (word `shiftR` 24), "last_core" .= ((word `shiftR` 23) .&. 1), "last_caller" .= hex (4 * (word .&. 0x7fffff)) ]
    -- K7c's words. A call word is op << 24 (1 create, 2 reset delete, 3 clear delete) over r0 bits 0..24 when entered,
    -- over status byte << 16 | slot when returned; an entered call that differs from the returned one stopped inside the
    -- body.
    taskRecordsJson p =
      let (calls, created, entered, returned) = (pageWord p 0x08, pageWord p 0x0c, pageWord p 0x10, pageWord p 0x14)
          difference index = (pageWord p (0x18 + 4 * (index `div` 4)) `shiftR` fromIntegral (8 * (index `mod` 4))) .&. 0xff
      in object
        [ "page" .= pagePresent p, "creates" .= low calls, "deletes" .= high calls
        , "created" .= high created, "last_created_slot" .= low created
        , "entered" .= object ["op" .= recordOp entered, "slot" .= low entered, "class" .= ((entered `shiftR` 16) .&. 0xff)]
        , "returned" .= object ["op" .= recordOp returned, "slot" .= low returned
            , "status" .= (fromIntegral (fromIntegral ((returned `shiftR` 16) .&. 0xff) :: Int8) :: Int)]
        , "in_progress" .= (entered `shiftR` 24 /= returned `shiftR` 24 || low entered /= low returned)
        , "differences" .= object [K.fromString name .= difference index | (index, name) <- zip [0 ..] recordDifferences] ]
    recordOp word = case word `shiftR` 24 of
      1 -> "create" :: String
      2 -> "reset-delete"
      3 -> "clear-delete"
      _ -> "none"
    recordDifferences =
      [ "id_out_of_range", "priority_out_of_range", "stack_bytes_wrap", "create_live_record"
      , "create_stale_binding", "delete_live_record", "delete_stale_binding", "delete_missing_definition" ]
    -- K9's `LAST`: counter index, task slot, priority after the call. 0 before the first call, and for an insert kept
    -- for slot 1 at priority 0.
    schedulerJson p = let last' = pageWord p 0x08 in object
      [ "page" .= pagePresent p, "called" .= (last' /= 0)
      , "last_counter" .= if last' == 0 then "none" else nameOf schedulerCounters (last' .&. 0x1f)
      , "last_slot" .= if last' == 0 then 0 else ((last' `shiftR` 5) .&. 0x1fff) `div` 56 + 1
      , "last_priority" .= (last' `shiftR` 18) ]
    -- K10's `LAST`: the left task's record, its top byte the switch reason. 0 before the first switch.
    dispatchJson p = let last' = pageWord p 0x08 in object
      [ "page" .= pagePresent p, "last_switch" .= switchName (last' `shiftR` 24)
      , "last_task" .= hex (if last' == 0 then 0 else 0x40000000 + (last' .&. 0xffffff)) ]
    switchName reason = case reason of
      1 -> "save" :: String
      2 -> "save-discard"
      3 -> "irq"
      4 -> "irq-discard"
      _ -> "none"
    rowsJson = object
      [ "group_word" .= hex groups, "pages" .= [pageName (rowsPage p) | p <- pageRows, rowsInTable p]
      , "skipped" .= at 0x400 ]
    half offset = let word = at (offset - offset `mod` 4) in if offset `mod` 4 == 0 then word `mod` 0x10000 else word `div` 0x10000
    range offset count = [hex (at (offset + 4 * i)) | i <- [0 .. count - 1]]
    taskJson offset = object
      [ "id" .= at offset, "present" .= (at (offset + 4) /= 0), "stack_scanned" .= (at (offset + 4) < 0x80000000)
      , "domain" .= ((at (offset + 4) `div` 0x10000) `mod` 0x8000)
      , "slot" .= (at (offset + 4) `mod` 0x10000), "state" .= (at (offset + 8) `mod` 0x100)
      , "priority" .= ((at (offset + 8) `div` 0x100) `mod` 0x100), "flags" .= ((at (offset + 8) `div` 0x10000) `mod` 0x100)
      , "stack_base" .= hex (at (offset + 12)), "stack_bytes" .= at (offset + 16), "untouched_bytes" .= at (offset + 20)
      , "high_water_bytes" .= (at (offset + 16) - min (at (offset + 16)) (at (offset + 20))) ]
    progressAt offset
      | offset < 0x0e0 = at (0x18c + offset)
      | offset >= 0x100 && offset < 0x13c = at (0x18c + 0x0e0 + offset - 0x100)
      | offset >= 0x180 && offset < 0x1a0 = at (0x18c + 0x11c + offset - 0x180)
      | offset >= 0x1c0 && offset < 0x1e0 = at (0x18c + 0x13c + offset - 0x1c0)
      | otherwise = 0
    entryNames = ["isr_one", "isr_zero", "scheduler_register", "capture", "item_configuration", "range_packet", "range_enabled"
      , "group_options", "commit", "commit_zero", "commit_one", "blank", "frame_step", "fifo_guard"] :: [String]
    progressJson = object
      [ "entries" .= object [ fromString' name .= object ["entered" .= progressAt (16 * i), "returned" .= progressAt (16 * i + 4)
          , "first_tick" .= progressAt (16 * i + 8), "last_tick" .= progressAt (16 * i + 12)] | (i, name) <- zip [0 ..] entryNames ]
      , "modal_last_event" .= hex (progressAt 0x100), "guard_last_residue" .= hex (progressAt 0x104)
      , "attach_ordinal" .= progressAt 0x108, "attach_released" .= progressAt 0x10c
      , "capture_reset" .= object ["waits" .= (progressAt 0x110 .&. 0xffff), "expiries" .= (progressAt 0x110 `shiftR` 16)
          , "last_elapsed_timer_counts" .= progressAt 0x114]
      , "commit_registrations" .= progressAt 0x118, "commit_registration_result" .= hex (progressAt 0x11c)
      , "isr_registrations" .= progressAt 0x120, "isr_registration_result" .= hex (progressAt 0x124)
      , "isr_timing_status_first" .= hex (progressAt 0x128), "isr_timing_status_last" .= hex (progressAt 0x12c)
      , "buffers_published" .= progressAt 0x130, "buffers_published_first_tick" .= progressAt 0x134
      , "pending_skips" .= progressAt 0x138
      , "render" .= object
          [ "modal_dispatches" .= progressAt 0x180, "modal_last_controller" .= progressAt 0x184
          , "presenter_calls" .= progressAt 0x188, "presenter_last_event" .= hex (progressAt 0x18c)
          , "presenter_first_tick" .= progressAt 0x190 ]
      , "lamp" .= object
          [ "code" .= hex (progressAt 0x194), "start_tick" .= progressAt 0x198, "stores" .= progressAt 0x19c ]
      , "frame_words" .= [hex (progressAt (0x180 + 4 * i)) | i <- [0 .. 7]]
      , "panel_write" .= object
          [ "entered" .= progressAt 0x1c0, "returned" .= progressAt 0x1c4, "first_tick" .= progressAt 0x1c8
          , "last_tick" .= progressAt 0x1cc, "last_register" .= hex (progressAt 0x1d0 `shiftR` 16)
          , "last_value" .= hex (progressAt 0x1d0 .&. 0xffff), "last_residue" .= hex (progressAt 0x1d4)
          , "configure_failures" .= progressAt 0x1d8, "last_result" .= (fromIntegral (progressAt 0x1dc) :: Int32) ] ]
    fromString' = K.fromString
    timerRow domain = let row offset = at (0x314 + 0x10 * domain + offset) in (row 0x00, row 0x04, row 0x08)
    timerKernel domain = let word index = at (0x334 + 28 * domain + 4 * index) in
      (word 0, word 1, word 2, word 3, word 4, word 5, word 6)
    cursor = at 0x36c
    -- Signed clock units from the tick word to node 1's expiry.
    dueIn domain = let (tick, _, _, expiry, _, _, _) = timerKernel domain
      in fromIntegral (fromIntegral (expiry - tick) :: Int32) :: Integer
    causes = concat
      [ [ name ++ "-" ++ label
        | let (linked, exhausted, _) = timerRow domain
        , (name, count) <- [("linked-entry-refused", linked), ("arena-exhausted", exhausted)], count /= 0 ]
        ++ [ "heap-count-corrupt-" ++ label | let (_, _, count, _, _, _, _) = timerKernel domain, count > 184 ]
        ++ [ "head-overdue-" ++ label | let (_, _, count, _, _, _, _) = timerKernel domain, count /= 0, dueIn domain < -10 ]
      | (domain, label) <- zip [0, 1] ["a", "b"] ]
      ++ [ "task-pool-in-timer-arena" | cursor .&. 0xbfffffff > 0xa5a200 ]
    domainJson domain =
      let (linked, exhausted, lastEntry) = timerRow domain
          (tick, base, count, expiry, entry, callback, highest) = timerKernel domain
      in object
        [ "owned" .= object
            [ "linked_refusals" .= linked, "exhausted_refusals" .= exhausted, "last_refused_entry" .= hex lastEntry ]
        , "kernel" .= object
            [ "tick" .= tick, "ticks" .= (if tick == 0 then 0 else tick `div` 10 - 1), "base" .= base, "count" .= count
            , "high_water" .= highest, "head_expiry" .= expiry, "head_entry" .= hex entry, "head_callback" .= hex callback
            , "head_due_in" .= (if count == 0 then Nothing else Just (dueIn domain)) ] ]
    -- `xm1_trace_wire::card_reads`.
    cardReadsJson = let word = at 0x320 in object
      [ "entered" .= (word `shiftR` 31 == 1), "refused_while_ready" .= ((word `shiftR` 28) .&. 7), "never_ready" .= ((word `shiftR` 24) .&. 15)
      , "reported" .= ((word `shiftR` 18) .&. 63), "silent" .= ((word `shiftR` 12) .&. 63), "errors" .= hex (word .&. 0xfff) ]
    timerJson = object
      [ "a" .= domainJson 0, "b" .= domainJson 1, "task_pool_cursor" .= hex cursor
      , "causes" .= (causes :: [String]) ]
    -- `queue_progress` is present when its staged magic "QPG1" reads back.
    queuePage = nth queueWords 0 == 0x31475051
    queueWord domain index = nth queueWords (1 + 8 * domain + index)
    low word = word .&. 0xffff
    high word = word `shiftR` 16
    idName :: Word32 -> String
    idName value = "0x" ++ showHex value ""
    dropping domain = [b | i <- [0 .. 3], let b = (queueWord domain 2 `shiftR` (8 * i)) .&. 0xff, b /= 0]
    -- A tally: a count in the low half, the id it last counted in the high half.
    tally domain index name idKey = let word = queueWord domain index in
      [fromString' name .= low word, fromString' idKey .= idName (high word)]
    gateSample index = let sample = at (gateChannelsAt + 4 * index) in
      (sample .&. 0xff, (sample `shiftR` 8) .&. 0xff, (sample `shiftR` 16) .&. 0xff, sample `shiftR` 24)
    queueCauses = concat
      [ [ cause ++ "-" ++ label ++ ":" ++ idName (high w)
        | (cause, index) <- [("queue-full-drop", 0), ("pool-placeholder", 3), ("pool-exhausted", 4), ("release-divergent", 5), ("create-divergent", 6)]
        , let w = queueWord domain index, low w /= 0 ]
      | queuePage, (domain, label) <- zip [0, 1] ["a", "b"] ]
      ++ [ "gate-channel-full" | let (_, _, highWater, _) = gateSample 0, highWater >= 20 ]
    queueDomainJson domain = object (
      tally domain 0 "drops" "last_dropped_channel"
      ++ [ "highest_water_channel" .= idName (low (queueWord domain 1)), "highest_water" .= high (queueWord domain 1)
         , "dropping_channels" .= map idName (dropping domain) ]
      ++ tally domain 3 "placeholder_takes" "last_placeholder_pool"
      ++ tally domain 4 "exhaustions" "last_exhausted_pool"
      ++ tally domain 5 "divergent_releases" "last_divergent_release_pool"
      ++ tally domain 6 "divergent_creates" "last_divergent_create_pool"
      ++ [ "control_count" .= queueWord domain 7 ])
    gateJson index = let (count, write, highWater, drops) = gateSample index in
      object ["count" .= count, "write_index" .= write, "high_water" .= highWater, "drops" .= drops]
    queueJson = object
      [ "page" .= queuePage
      , "a" .= queueDomainJson 0, "b" .= queueDomainJson 1
      , "channel_0x3b" .= gateJson 0, "channel_0x22" .= gateJson 1
      , "dispatch_last_error" .= (fromIntegral (at lastErrorAt) :: Int32)
      , "causes" .= (queueCauses :: [String]) ]
    -- `semaphore_progress` is present when its staged magic "SPG1" reads back.
    semaphorePage = nth semaphoreWords 0 == 0x31475053
    semaphoreWord domain index = nth semaphoreWords (1 + 8 * domain + index)
    namedIds = [53, 22] :: [Word32]
    named index = let field i = at (namedAt + 16 * index + 4 * i) in (field 0, field 1, field 2, field 3)
    gateIds = [1, 28, 34, 59, 73] :: [Word32]
    gateTask index = let field i = at (gateWaitsAt + 16 * index + 4 * i) in (field 0, field 1, field 2, field 3)
    -- Domain A's semaphore number for a waited queue address inside its control table (A 0x4005af0c, 16 B each).
    semaphoreOf queue
      | queue >= 0x4005af0c && queue < 0x4005af0c + 16 * 250 && (queue - 0x4005af0c) `mod` 16 == 0 =
          Just ((queue - 0x4005af0c) `div` 16 + 1)
      | otherwise = Nothing
    -- A gate task in WAIT on an A semaphore's queue at the sample; ordinary contention shows here too.
    gateWaiting index = let (state, _, queue, _) = gateTask index
      in if state .&. 0x02 /= 0 then semaphoreOf queue else Nothing
    -- Domain A's flag number for a waited queue address inside its control table (A 0x400624b4, 16 B each).
    flagOf queue
      | queue >= 0x400624b4 && queue < 0x400624b4 + 16 * 120 && (queue - 0x400624b4) `mod` 16 == 0 =
          Just ((queue - 0x400624b4) `div` 16 + 1)
      | otherwise = Nothing
    gateFlagWaiting index = let (state, _, queue, _) = gateTask index
      in if state .&. 0x02 /= 0 then flagOf queue else Nothing
    -- `semaphore-timeout` counts every -50 a timed wait returned, ordinary finite expiries and timeout 0 included.
    semaphoreCauses = concat
      [ [ cause ++ "-" ++ label ++ ":" ++ show (high w)
        | (cause, index) <- [("semaphore-timeout", 1), ("semaphore-delete-with-waiters", 3)]
        , let w = semaphoreWord domain index, low w /= 0 ]
      | semaphorePage, (domain, label) <- zip [0, 1] ["a", "b"] ]
    semaphoreDomainJson domain = object (
      [ "blocked" .= low (semaphoreWord domain 0), "last_blocked" .= high (semaphoreWord domain 0)
      , "timeouts" .= low (semaphoreWord domain 1), "last_timeout" .= high (semaphoreWord domain 1)
      , "task_wakes" .= low (semaphoreWord domain 2), "handler_signals" .= high (semaphoreWord domain 2)
      , "deletes_with_waiters" .= low (semaphoreWord domain 3), "last_delete_with_waiters" .= high (semaphoreWord domain 3)
      , "deepest_queue" .= low (semaphoreWord domain 4), "deepest_semaphore" .= high (semaphoreWord domain 4)
      , "last_timeout_task_slot" .= low (semaphoreWord domain 5)
      , "overflows" .= low (semaphoreWord domain 6), "last_overflow" .= high (semaphoreWord domain 6)
      , "control_count" .= semaphoreWord domain 7 ])
    namedJson index = let (count, maximum', head', row) = named index in object
      [ "semaphore" .= (namedIds !! index), "count" .= count, "maximum" .= maximum', "first_waiter" .= hex head'
      , "blocked" .= (row .&. 0xffff), "timeouts" .= ((row `shiftR` 16) .&. 0xff), "overflows" .= (row `shiftR` 24) ]
    gateTaskJson index = let (state, record, queue, first) = gateTask index in object
      [ "id" .= (gateIds !! index), "state" .= (state .&. 0xff), "priority" .= ((state `shiftR` 8) .&. 0xff)
      , "last_waited_semaphore" .= (state `shiftR` 24), "wait_record" .= hex record, "waited_queue" .= hex queue
      , "waited_semaphore" .= semaphoreOf queue, "blocked_on_semaphore" .= gateWaiting index
      , "waited_flag" .= flagOf queue, "blocked_on_flag" .= gateFlagWaiting index, "wait_word0" .= hex first ]
    semaphoreJson = object
      [ "page" .= semaphorePage
      , "a" .= semaphoreDomainJson 0, "b" .= semaphoreDomainJson 1
      , "named" .= [namedJson index | index <- [0 .. length namedIds - 1]]
      , "gate_tasks" .= [gateTaskJson index | index <- [0 .. length gateIds - 1]]
      , "causes" .= (semaphoreCauses :: [String]) ]
    -- `flag_progress` is present when its staged magic "FPG1" reads back. Domain A's summary is 10 words after the
    -- magic, domain B's first four follow, then the named rows of four words each.
    flagPage = nth flagWords 0 == 0x31475046
    flagWord domain index = nth flagWords (if domain == (0 :: Int) then 1 + index else 11 + index)
    flagIds = [28, 72, 73] :: [Word32]
    flagNamed index = let field i = nth flagWords (15 + 4 * index + i) in (field 0, field 1, field 2, field 3)
    -- `flag-timeout` counts every -50 a timed wait returned, ordinary finite expiries and timeout 0 included.
    flagCauses =
      [ cause ++ "-a:" ++ show (high w)
      | flagPage, (cause, index) <- [("flag-timeout", 1), ("flag-second-waiter", 4), ("flag-delete-with-waiter", 5)]
      , let w = flagWord 0 index, low w /= 0 ]
    flagTally domain index name idKey = let w = flagWord domain index in
      [fromString' name .= low w, fromString' idKey .= high w]
    flagNamedJson index = let (pattern, wanted, row0, row1) = flagNamed index in object
      [ "flag" .= (flagIds !! index), "pattern" .= hex pattern, "waiting_wanted" .= hex wanted
      , "waits" .= low row0, "sets" .= high row0, "blocked" .= low row1, "timeouts" .= ((row1 `shiftR` 16) .&. 0xff)
      , "handler_wakes" .= (row1 `shiftR` 24) ]
    flagJson = object
      [ "page" .= flagPage
      , "a" .= object (flagTally 0 0 "blocked" "last_blocked" ++ flagTally 0 1 "timeouts" "last_timeout"
          ++ [ "task_wakes" .= low (flagWord 0 2), "handler_wakes" .= high (flagWord 0 2)
             , "task_sets" .= low (flagWord 0 3), "handler_sets" .= high (flagWord 0 3) ]
          ++ flagTally 0 4 "second_waiters" "last_second_waiter" ++ flagTally 0 5 "deletes_with_waiter" "last_delete_with_waiter"
          ++ flagTally 0 6 "finite_waits" "last_finite_wait" ++ flagTally 0 7 "handler_domain_differs" "last_handler_domain_differs"
          ++ [ "last_timeout_task_slot" .= low (flagWord 0 8), "control_count" .= flagWord 0 9 ])
      , "b_class2_from_a" .= object (flagTally 1 0 "blocked" "last_blocked" ++ flagTally 1 1 "timeouts" "last_timeout"
          ++ [ "task_wakes" .= low (flagWord 1 2), "handler_wakes" .= high (flagWord 1 2)
             , "task_sets" .= low (flagWord 1 3), "handler_sets" .= high (flagWord 1 3) ])
      , "named" .= [flagNamedJson index | index <- [0 .. length flagIds - 1]]
      , "causes" .= (flagCauses :: [String]) ]
    -- `helper_progress` is present when its staged magic "HPG1" reads back. Its first 13 summary words follow the
    -- magic, then the gate-task rows of two words each.
    helperPage = nth helperWords 0 == 0x31475048
    helperWord index = nth helperWords (1 + index)
    helperName :: Word32 -> String
    helperName code = case code of
      1 -> "release"
      2 -> "forced-release"
      3 -> "enqueue"
      4 -> "timed-enqueue"
      5 -> "arm"
      _ -> "none"
    helperGateJson index = let row = nth helperWords (14 + 2 * index) in object
      [ "id" .= (gateIds !! index), "helper" .= helperName (row `shiftR` 24)
      , "caller_return" .= hex (row .&. 0xffffff), "tick" .= nth helperWords (15 + 2 * index) ]
    -- Release anomalies stock does not check.
    helperCauses =
      [ cause ++ "-a:" ++ show count
      | helperPage, (cause, count) <- [("helper-wait-block-null", low (helperWord 11)), ("helper-release-not-waiting", high (helperWord 11))]
      , count /= 0 ]
    helperJson = object
      [ "page" .= helperPage
      , "releases" .= helperWord 0, "release_timers" .= helperWord 1, "release_terminates" .= helperWord 2
      , "release_priorities" .= helperWord 3, "release_suspended" .= helperWord 4, "release_changed" .= helperWord 5
      , "forced_releases" .= helperWord 6, "enqueues" .= low (helperWord 7), "timed_enqueues" .= high (helperWord 7)
      , "arms" .= helperWord 8, "last_arm_ticks" .= helperWord 9
      , "nonempty_fifo_enqueues" .= low (helperWord 10), "nonempty_priority_enqueues" .= high (helperWord 10)
      , "wait_block_null" .= low (helperWord 11), "not_waiting" .= high (helperWord 11), "control_count" .= helperWord 12
      , "gate_tasks" .= [helperGateJson index | index <- [0 .. length gateIds - 1]]
      , "causes" .= (helperCauses :: [String]) ]
    -- `own_first_progress` is present when its staged magic "OFP1" reads back. Its build id and three core-0 call
    -- counts follow the magic; the five critical words are sampled whether or not it is.
    ownFirstPage = nth ownFirstWords 0 == 0x3150464f
    ownFirstWord index = if ownFirstPage then nth ownFirstWords (1 + index) else 0
    lockHolder :: Word32 -> String
    lockHolder word = case word of
      0 -> "free"
      0x11 -> "irq-core0"
      0x12 -> "irq-core1"
      0x21 -> "critical-core0"
      0x22 -> "critical-core1"
      _ -> "other"
    ownFirstJson = object $ buildOf "own_first" (ownFirstWord 0) ++
      [ "page" .= ownFirstPage
      , "core_index_calls" .= ownFirstWord 1, "context_calls" .= ownFirstWord 2, "task_id_calls" .= ownFirstWord 3
      , "global_lock" .= hex (at criticalAt), "global_lock_holder" .= lockHolder (at criticalAt)
      , "nested_critical" .= at (criticalAt + 4), "context_a" .= hex (at (criticalAt + 8)), "context_b" .= hex (at (criticalAt + 12))
      , "dispatch_enabled_a" .= hex (at (criticalAt + 16)) ]
    -- `task_progress` is present when its staged magic "TKP1" reads back. Its build id follows, then its gate rows
    -- (slot offset | outcome << 16, T+0x0c, tick) and its four wake and sleep counts.
    taskPage = nth taskWords 0 == 0x31504b54
    taskGateIds = [1, 28, 34, 59, 71, 72, 73] :: [Word32]
    serviceName :: Word32 -> String
    serviceName slot = case slot of
      0x08 -> "activate-handler"
      0x0c -> "activate"
      0x10 -> "cancel-activation"
      0x14 -> "exit"
      0x20 -> "get-priority"
      0x24 -> "sleep"
      0x2c -> "wake"
      0x30 -> "wake-handler"
      0x34 -> "cancel-wake"
      0x40 -> "suspend"
      0x44 -> "resume"
      0x50 -> "raise"
      0x54 -> "raise-handler"
      0x58 -> "disable-exception"
      0x5c -> "enable-exception"
      0x118 -> "rotate-domain"
      0x11c -> "rotate"
      0x120 -> "rotate-domain-handler"
      0x124 -> "rotate-handler"
      0x140 -> "disable-dispatch"
      0x144 -> "enable-dispatch"
      _ -> "none"
    taskWord index = if taskPage then nth taskWords (1 + index) else 0
    counts = 1 + 3 * length taskGateIds
    outcomeName :: Word32 -> String
    outcomeName code = case code of
      1 -> "readied"
      2 -> "queued"
      3 -> "consumed"
      4 -> "blocked"
      5 -> "refused"
      6 -> "resumed"
      7 -> "released"
      _ -> "done"
    taskGateJson index = let op = taskWord (1 + 3 * index) in object
      [ "slot" .= (taskGateIds !! index), "last_service" .= serviceName (op .&. 0xfff), "outcome" .= outcomeName ((op `shiftR` 16) .&. 7) ]
    -- `core1_regions`' settled record: done word, tick, CP14 identity, CRC32 of its 27 sampled words.
    core1Words = pageOf "core1_regions" (words' 0x5d4 4)
    core1Sample = core1SettledSample (nth core1Words 0)
    core1Json = object
      [ "settled" .= isJust core1Sample, "sample" .= fromMaybe 0 core1Sample, "done" .= hex (nth core1Words 0)
      , "tick" .= nth core1Words 1, "identity" .= hex (nth core1Words 2), "crc32" .= hex (nth core1Words 3)
      , "predicted_crc32" .= hex (core1PredictedCrc (nth core1Words 0))
      , "matches_body_prediction" .= (isJust core1Sample && nth core1Words 3 == core1PredictedCrc (nth core1Words 0)) ]
    taskServicesJson = object $ buildOf "task_services" (taskWord 0) ++
      [ "page" .= taskPage
      , "wakes_readied" .= taskWord counts, "wakes_queued" .= taskWord (counts + 1)
      , "sleeps_consumed" .= taskWord (counts + 2), "sleeps_blocked" .= taskWord (counts + 3)
      , "gate_tasks" .= [taskGateJson index | index <- [0 .. length taskGateIds - 1]] ]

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

-- | `xm1_trace_wire::journal_area_progress`: the generations before this one, as the card area took them.
-- | `xm1_trace_wire::vector_progress`, by the byte offset of its words.
vectorsJson :: (Word32 -> Word32) -> Value
vectorsJson word = object
  [ "step" .= fromMaybe ("unknown " ++ show (word 0)) (lookup (word 0) steps)
  , "core0" .= reached (word 4), "core1" .= reached (word 8), "it_returns" .= word 12 ]
  where
    steps = [(0, "not armed"), (1, "core 1 armed"), (2, "core 1 asked"), (3, "core 0 switched"), (4, "no worker of core 1 took the switch")]
    stages = [(0, "none"), (1, "entered"), (2, "lock claimed"), (3, "handler returned"), (4, "exit reached")] :: [(Word32, String)]
    reached 0 = object ["switched" .= False]
    reached value = object ["switched" .= True, "stage" .= fromMaybe "unknown" (lookup (value .&. 0xf) stages)
      , "depth" .= (value `shiftR` 4 .&. 0xf), "first_ended" .= (value .&. 0x100 == 0)]

copiesJson :: Word32 -> Word32 -> Value
copiesJson copies' failure = object
  [ "written" .= [n | n <- [2 .. 5 :: Int], testBit copies' n]
  , "ended_at" .= if failure == 0 then Nothing else Just generation
  , "ended_by" .= if failure == 0 then "none" else "generation " ++ show generation ++ ", " ++ step ++ ": " ++ cause ]
  where
    generation = failure `shiftR` 8 .&. 0xff
    status = failure `shiftR` 16 .&. 0x7fff
    cause | not (testBit failure 31) = "not as expected, or four failed tries"
          | status == 0 = "the volume changed"
          | status == 0x4000 = "took longer than 2 s, may have failed"
          | status .&. 0x7fc0 == 0x4000 = "took longer than 2 s, transfer status 0x" ++ showHex (status .&. 0x3f) ""
          | otherwise = "transfer status 0x" ++ showHex status ""
    step = case failure .&. 0xff of { 1 -> "sector 0"; 2 -> "marker"; 3 -> "the slot to write"; 4 -> "the file's record"; 5 -> "write"; other -> "step " ++ show other }
