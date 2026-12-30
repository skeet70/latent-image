{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), encode, withObject, (.:))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (parseMaybe)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Bits (complement, shiftL, testBit, (.&.), (.|.))
import Data.Either (isLeft)
import Data.String (fromString)
import Data.List (isInfixOf)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word8, Word16, Word32)
import JournalTable
import Replacement.FixedImage.Record (crc32)
import StartupJournal

le32 :: Word32 -> B.ByteString
le32 value = B.pack [fromIntegral (value `div` 256 ^ i) | i <- [0 .. 3 :: Int]]

le16 :: Word16 -> B.ByteString
le16 value = B.pack [fromIntegral (value `div` 256 ^ i) | i <- [0 .. 1 :: Int]]

record :: (Word32, Word16, Word8, Word32, Word32) -> B.ByteString
record (clock, site, kind, a, b) = le32 clock <> le16 site <> B.singleton kind <> B.singleton 0 <> le32 a <> le32 b

seedSlot :: B.ByteString
seedSlot = body <> le32 (crc32 body)
  where body = "XM1JNL01BOOTJ001" <> le32 1 <> B.replicate (4092 - 20) 0

emptySlot :: B.ByteString
emptySlot = B.concat [B.replicate 512 (fromIntegral (0xa0 + index)) | index <- [0 .. 7 :: Int]]

-- | A BOOTJ003 slot: the sample, the recorder digest, both rings' headers and records, the summary,
-- the Task28 stack field and the startup-state block, all at the wire offsets.
slot :: Word32 -> Word32 -> Word32 -> [Word32] -> [(Word32, Word16, Word8, Word32, Word32)]
  -> (Word32, Word32, [(Int, (Word32, Word16, Word8, Word32, Word32))]) -> B.ByteString
slot generation build tick traceWords_ records wrap = stateSlot generation build tick traceWords_ records wrap [0x31425453]

stateSlot :: Word32 -> Word32 -> Word32 -> [Word32] -> [(Word32, Word16, Word8, Word32, Word32)]
  -> (Word32, Word32, [(Int, (Word32, Word16, Word8, Word32, Word32))]) -> [Word32] -> B.ByteString
stateSlot = layoutSlot 52 0x314

-- | A slot with the given wrapping-ring capacity and startup-state bytes: S3's 52 and 0x314, K1's 46 and 0x370.
layoutSlot :: Int -> Int -> Word32 -> Word32 -> Word32 -> [Word32] -> [(Word32, Word16, Word8, Word32, Word32)]
  -> (Word32, Word32, [(Int, (Word32, Word16, Word8, Word32, Word32))]) -> [Word32] -> B.ByteString
layoutSlot = capacitySlot 64

-- | `layoutSlot` with the given keep-first capacity: 64 up to K7a, 53 in KD1.
capacitySlot :: Int -> Int -> Int -> Word32 -> Word32 -> Word32 -> [Word32] -> [(Word32, Word16, Word8, Word32, Word32)]
  -> (Word32, Word32, [(Int, (Word32, Word16, Word8, Word32, Word32))]) -> [Word32] -> B.ByteString
capacitySlot = formatSlot ("XM1JNL01BOOTJ003", 4096, 24)

-- | `capacitySlot` for a record with the given tag, bytes and request rows.
formatSlot :: (B.ByteString, Int, Int) -> Int -> Int -> Int -> Word32 -> Word32 -> Word32 -> [Word32] -> [(Word32, Word16, Word8, Word32, Word32)]
  -> (Word32, Word32, [(Int, (Word32, Word16, Word8, Word32, Word32))]) -> [Word32] -> B.ByteString
formatSlot (tag, size, requestRows) capacity wrapCapacity_ stateBytes generation build tick traceWords_ records (wrapFirst, wrapWritten, wrapRecords) state = body <> le32 (crc32 body)
  where
    header = tag <> le32 generation <> le32 build <> le32 tick <> le32 0 <> le32 0 <> le32 15126528
    trace = B.concat (map le32 (take 14 (traceWords_ ++ repeat 0)))
    ringHeader = B.concat (map le32 [16, fromIntegral capacity, fromIntegral (length records), 0, 0, 0x4b434954, 2996400, 0])
    keep = B.concat (map record records) <> B.replicate ((capacity - length records) * 16) 0
    wrapHeader = B.concat (map le32 [16, fromIntegral wrapCapacity_, wrapFirst, wrapWritten])
    wrapArea = B.concat [maybe (B.replicate 16 0) record (lookup index wrapRecords) | index <- [0 .. wrapCapacity_ - 1]]
    summary = B.replicate (8 + requestRows * 16 + 64 * 12) 0
    stack = B.replicate 16 0
    stateBlock = B.concat (map le32 state) <> B.replicate (stateBytes - 4 * length state) 0
    padded = header <> B.replicate (168 - B.length header) 0 <> trace <> ringHeader <> keep <> wrapHeader <> wrapArea <> summary <> stack <> stateBlock
    body = padded <> B.replicate (size - 4 - B.length padded) 0

-- | A record in the card area: K1's rings, and the state block up to the CRC.
areaRecord :: Word32 -> B.ByteString
areaRecord generation = formatSlot ("XM1JNL01BOOTJ004", 4032, 20) 52 7 0x6a4 generation 7 (10 * generation) [] [] (0, 0, []) [0x32425453, 99]

areaSeed :: Word32 -> B.ByteString
areaSeed word = body <> le32 (crc32 body)
  where body = "XM1JNL01BOOTJ001" <> le32 word <> B.replicate (4028 - 20) 0

genSlot :: Word32 -> Word32 -> Word32 -> [(Word32, Word16, Word8, Word32, Word32)] -> B.ByteString
genSlot generation build tick records = slot generation build tick [] records (0, 0, [])

flipAt :: Int -> B.ByteString -> B.ByteString
flipAt at bytes = B.take at bytes <> B.singleton (complement (B.index bytes at)) <> B.drop (at + 1) bytes

status :: B.ByteString -> B.ByteString -> String
status a b = recoveryStatus (startupSlots M.empty a b)

reached :: B.ByteString -> B.ByteString -> Word32
reached a b = recoveryGeneration (startupSlots M.empty a b)

reason :: B.ByteString -> B.ByteString -> String
reason a b = recoveryReason (startupSlots M.empty a b)

invalidReason :: B.ByteString -> B.ByteString -> String
invalidReason a b = case recoverySlotA (startupSlots M.empty a b) of
  SlotInvalid text -> text
  _ -> ""

invalidReasonB :: B.ByteString -> B.ByteString -> String
invalidReasonB a b = case recoverySlotB (startupSlots M.empty a b) of
  SlotInvalid text -> text
  _ -> ""

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

contains :: String -> String -> Bool
contains = isInfixOf

wrapOf :: B.ByteString -> B.ByteString -> Maybe StartupWrap
wrapOf a b = case recoverySample (startupSlots M.empty a b) of
  Just sample -> Just (generationWrap sample)
  Nothing -> Nothing

clockOf :: Value -> Maybe Integer
clockOf = parseMaybe (withObject "event" (.: "clock"))

-- | The decoded `timer` object of the newest generation's state, when the block holds one.
timerOf :: B.ByteString -> B.ByteString -> Maybe Value
timerOf = stateFieldOf "timer"

stateFieldOf :: String -> B.ByteString -> B.ByteString -> Maybe Value
stateFieldOf name a b = case startupRecoveryJson (startupSlots M.empty a b) of
  Object top -> case KM.lookup "state" top of
    Just (Object state) -> KM.lookup (fromString name) state
    _ -> Nothing
  _ -> Nothing

stateOf :: B.ByteString -> B.ByteString -> Maybe [Word32]
stateOf a b = generationState <$> recoverySample (startupSlots M.empty a b)

traceOf :: B.ByteString -> B.ByteString -> Maybe [Word32]
traceOf a b = case recoverySample (startupSlots M.empty a b) of
  Just sample -> Just (generationTrace sample)
  Nothing -> Nothing

main :: IO ()
main = do
  let two = genSlot 2 7 10 []
      three = genSlot 3 7 20 []
      four = genSlot 4 7 30 []
      five = genSlot 5 7 40 []
      otherBuild = genSlot 2 8 10 []
      corrupt = flipAt 100 three
      unknownKind = genSlot 3 7 20 [(1, 0x0a01, 0xff, 0, 0)]
      unknownKindSecond = genSlot 3 7 20 [(1, 0x0a01, 1, 0, 0), (2, 0x0a01, 0xff, 0, 0)]
  expect "A seed and B empty is seed" (status seedSlot emptySlot == "seed")
  let inArea a b = startupAreaJournal M.empty (a, b)
      areaStatus a b = recoveryStatus (inArea a b)
      (first, next) = (Just (areaSeed 1), Just (areaSeed 0))
  expect "the area's empty slots are the seed" (areaStatus first next == "seed")
  expect "the area's generations reach the same milestones" ([areaStatus first (Just (areaRecord 2)), areaStatus (Just (areaRecord 3)) (Just (areaRecord 2))
    , areaStatus (Just (areaRecord 5)) (Just (areaRecord 4))] == ["attach-checkpoint", "capacity-checkpoint", "play-complete"])
  expect "the area's state block starts at its own offset" ((take 2 . generationState <$> recoverySample (inArea first (Just (areaRecord 2)))) == Just [0x32425453, 99])
  expect "a slot with a foreign sector is no journal" (areaStatus first Nothing == "newer-invalid")
  expect "a record of the file's format is refused in the area, and the other way round" (areaStatus first (Just (B.take 4032 (genSlot 2 7 10 []))) == "newer-invalid"
    && status seedSlot (areaRecord 2 <> B.replicate 64 0) == "newer-invalid")
  let copyOf record_ = let body = "XM1JNL01BOOTJ004" <> B.drop 16 (B.take 2312 record_) <> B.take (4092 - 2376) (B.drop 2376 record_) in body <> le32 (crc32 body)
      file generation = formatSlot ("XM1JNL01BOOTJ003", 4096, 24) 52 7 0x6a4 generation 7 (10 * generation) [] [] (0, 0, []) [0x32425453, 99]
      seeds = (Just (areaSeed 1), Just (areaSeed 0))
  expect "unwritten slots agree" (areaCopies (seedSlot, emptySlot) seeds == [CopyEqual, CopyEqual])
  expect "a copy is the file's record without the empty end of its summary" (areaCopies (file 3, file 2) (Just (copyOf (file 3)), Just (copyOf (file 2))) == [CopyEqual, CopyEqual]
    && areaStatus (Just (copyOf (file 3))) (Just (copyOf (file 2))) == "capacity-checkpoint")
  expect "a missing copy, another generation's and a foreign slot are told apart" (areaCopies (file 3, file 2) (Just (areaSeed 1), Just (copyOf (file 4))) == [CopyMissing, CopyDiffers]
    && areaCopies (file 3, file 2) (Nothing, Just (copyOf (file 2))) == [CopyForeign, CopyEqual])
  let checked copied newest files areas = [(checkedRecord c, checkedSectors c) | c <- copyCheck copied newest (uncurry (startupSlots M.empty) files) (uncurry inArea areas) (areaCopies files areas)]
      equal = (Just (copyOf (file 5)), Just (copyOf (file 4)))
  expect "each generation's record stands beside its sectors"
    (checked ([2, 3, 4], Nothing) 5 (file 5, file 4) equal == [("written", "overwritten"), ("written", "overwritten"), ("written", "equal"), ("not in the record", "equal")])
  expect "a copy that is recorded and not there differs"
    (checked ([2, 3], Nothing) 4 (file 3, file 4) (Just (copyOf (file 3)), Just (areaSeed 0)) == [("written", "differs"), ("written", "equal"), ("not in the record", "differs")])
  expect "a changed copy differs, and a foreign sector is unreadable"
    (map snd (checked ([2, 3], Nothing) 4 (file 3, file 4) (Just (copyOf (genSlot 3 7 31 [])), Nothing)) == ["unreadable", "differs", "unreadable"])
  expect "the generation that ended the copies has its cause, and the later ones were not tried"
    (map fst (checked ([2], Just (3, "slow")) 5 (file 5, file 4) (first, Just (copyOf (file 2)))) == ["written", "slow", "not tried", "not in the record"])
  expect "the area's second seed is not one of the file's" (status (areaSeed 0 <> B.replicate 64 0) emptySlot == "inconsistent")
  expect "A seed and B generation 2 is attach-checkpoint" (status seedSlot two == "attach-checkpoint")
  expect "A generation 3 and B generation 2 is capacity-checkpoint" (status three two == "capacity-checkpoint")
  expect "A generation 3 and B generation 4 is play-open-checkpoint" (status three four == "play-open-checkpoint")
  expect "A generation 5 and B generation 4 is play-complete" (status five four == "play-complete")
  expect "a generation past 5 is not a journal generation" (status five (genSlot 6 7 50 []) == "torn")
  expect "a newer generation in the older slot is inconsistent" (status four three == "inconsistent")
  expect "the newest generation is reported" (reached three four == 4)
  expect "equal ticks are ordered" (status (genSlot 3 7 10 []) two == "capacity-checkpoint")
  expect "A invalid and B generation 2 is a torn generation 3" (status corrupt two == "torn" && reached corrupt two == 2)
  expect "A invalid and B generation 4 is a torn generation 5" (status corrupt four == "torn" && reached corrupt four == 4)
  expect "A generation 3 and B invalid is a torn generation 4" (status three corrupt == "torn" && reached three corrupt == 3)
  expect "A seed and B invalid is newer-invalid" (status seedSlot corrupt == "newer-invalid")
  expect "a B corrupted before its write leaves A seed and reads newer-invalid"
    (status seedSlot (flipAt 100 two) == "newer-invalid")
  expect "the corrupted B names its CRC" (contains "CRC" (invalidReasonB seedSlot (flipAt 100 two)))
  expect "A empty and B empty is inconsistent" (status emptySlot emptySlot == "inconsistent")
  expect "A generation 2 and B generation 2 is inconsistent" (status two two == "inconsistent")
  expect "A generation 3 and B generation 3 is inconsistent" (status three three == "inconsistent")
  expect "a skipped generation is inconsistent" (status (genSlot 4 7 30 []) two == "inconsistent")
  expect "a build mismatch is inconsistent" (status three otherBuild == "inconsistent")
  expect "the build mismatch reason names the builds" (contains "builds differ" (reason three otherBuild))
  expect "a backward tick is inconsistent" (status three (genSlot 2 7 30 []) == "inconsistent")
  expect "the backward tick reason names the tick" (contains "tick" (reason three (genSlot 2 7 30 [])))
  expect "a seed after a generation is inconsistent" (status three seedSlot == "inconsistent")
  expect "an unknown kind makes its generation invalid" (status unknownKind two == "torn")
  expect "the unknown kind reason names the record index" (contains "record 0" (invalidReason unknownKind two))
  expect "an unknown kind after a known record names its index"
    (contains "record 1" (invalidReason unknownKindSecond two))
  expect "an empty A with B generation 2 is inconsistent" (status emptySlot two == "inconsistent")
  let wrapRecords = [(position, (fromIntegral (8 + position), 0x0a01, 1, 0, 0)) | position <- [0 .. 51 :: Int]]
      wrapped = slot 4 7 60 [] [] (8, 60, wrapRecords)
  expect "the wrapping ring keeps the latest records in order"
    (fmap (\w -> (wrapFirst w, wrapWritten w, wrapCapacity w, map fst (wrapEvents w))) (wrapOf three wrapped)
      == Just (8, 60, 52, [8 .. 59]))
  expect "a wrapped tail labels each record with the sequence the writer stored there"
    (fmap (\w -> [(number, clockOf event) | (number, event) <- wrapEvents w]) (wrapOf three wrapped)
      == Just [(number, Just number) | number <- [8 .. 59]])
  expect "the wrapping ring's stored count leaves its capacity" (fmap (\w -> wrapWritten w - wrapFirst w) (wrapOf three wrapped) == Just 52)
  let traced = slot 4 7 60 [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xdeadbeef, 0x52544d58, 1, 2] [] (0, 0, [])
  expect "the recorder digest is read from its own block"
    (traceOf three traced == Just [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xdeadbeef, 0x52544d58, 1, 2])
  let gated = stateSlot 2 7 10 [] [] (0, 0, []) [0x31425453, 1234, 0x00040003, 0x00020001, 0x00060005, 0x1f]
  expect "the startup-state block is read after the stack field"
    (fmap (take 6) (stateOf seedSlot gated) == Just [0x31425453, 1234, 0x00040003, 0x00020001, 0x00060005, 0x1f])
  expect "a generation without the startup-state magic is invalid"
    (status seedSlot (stateSlot 2 7 10 [] [] (0, 0, []) [0]) == "newer-invalid")
  expect "an S3 startup-state block has no timer fields" (timerOf seedSlot gated == Nothing)
  let k1 timer = layoutSlot 46 0x370 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x314 `div` 4 - 1) 0 ++ timer)
      refused = k1 [1, 0, 0x40058cdc]
      quiet = k1 (replicate 8 0 ++ [1000, 990, 2, 1010, 0x40058cdc, 0x44318, 5] ++ replicate 7 0 ++ [0x40a4ce00])
      overrun = k1 (replicate 22 0 ++ [0x40a5a400])
      causes = fmap (L.unpack . encode) . timerOf seedSlot
  expect "a linked-entry refusal in domain A is named a cause"
    (fmap (contains "\"causes\":[\"linked-entry-refused-a\"]") (causes refused) == Just True)
  expect "a pending head that is not overdue names no cause"
    (fmap (contains "\"causes\":[]") (causes quiet) == Just True)
  expect "a task-pool cursor above the allocatable end names the arena"
    (fmap (contains "task-pool-in-timer-arena") (causes overrun) == Just True)
  expect "a K1 startup-state block has no queue fields" (stateFieldOf "queue" seedSlot refused == Nothing)
  let k2 queue = layoutSlot 41 0x3c0 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x370 `div` 4 - 1) 0 ++ queue)
      magic = 0x31475051
      -- Domain A: three drops, the last on 0x3b; the 0x3b sample with high water 20 and 3 drops; last error -50.
      dropped = k2 ([3 .|. 0x3b `shiftL` 16, 0x3b .|. 20 `shiftL` 16, 0x3b] ++ replicate 13 0
        ++ [20 .|. 20 `shiftL` 16 .|. 3 `shiftL` 24, 0, 0xffffffce, magic])
      exhausted = k2 (replicate 4 0 ++ [7 .|. 0x3b `shiftL` 16] ++ replicate 13 0 ++ [0xffffffc2, magic])
      pageless = k2 ([3 .|. 0x3b `shiftL` 16] ++ replicate 17 0 ++ [0, 0])
      queueCauses = fmap (L.unpack . encode) . stateFieldOf "queue" seedSlot
  expect "a full-ring drop on Task 59's channel names the channel and the full gate channel"
    (fmap (contains "\"causes\":[\"queue-full-drop-a:0x3b\",\"gate-channel-full\"]") (queueCauses dropped) == Just True)
  expect "an exhausted pool names the pool"
    (fmap (contains "\"causes\":[\"pool-exhausted-a:0x3b\"]") (queueCauses exhausted) == Just True)
  expect "the dispatch last error decodes signed" (fmap (contains "\"dispatch_last_error\":-62") (queueCauses exhausted) == Just True)
  expect "without the page magic the counters name no cause"
    (fmap (contains "\"causes\":[]") (queueCauses pageless) == Just True)
  let k3 semaphore = layoutSlot 30 0x474 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x3c0 `div` 4 - 1) 0 ++ semaphore)
      -- Task 73 (the fifth gate row) in WAIT|OBJECT_QUEUED on semaphore 53's queue, A 0x4005af0c + 16 * 52.
      waiting = replicate 16 0 ++ replicate 8 0 ++ replicate 16 0 ++ [0x12, 0x4005669c, 0x4005af0c + 16 * 52, 0, 0x31475053]
      -- One timed wait on 22 returned -50.
      timedOut = [0, 1 .|. 22 `shiftL` 16] ++ replicate 42 0 ++ [0x31475053]
      semaphoreField = fmap (L.unpack . encode) . stateFieldOf "semaphore" seedSlot
  expect "a gate task waiting on a semaphore is a decoded field, not a cause"
    (fmap (\text -> contains "\"blocked_on_semaphore\":53" text && contains "\"causes\":[]" text) (semaphoreField (k3 waiting)) == Just True)
  expect "a -50 from a timed wait names the semaphore timeout counter"
    (fmap (contains "\"causes\":[\"semaphore-timeout-a:22\"]") (semaphoreField (k3 timedOut)) == Just True)
  let k4 semaphore flag = layoutSlot 23 0x4e0 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x3c0 `div` 4 - 1) 0 ++ semaphore ++ flag)
      -- Task 28 (the second gate row) in WAIT|OBJECT_QUEUED on flag 28's queue, A 0x400624b4 + 16 * 27.
      onFlag = replicate 24 0 ++ replicate 4 0 ++ [0x12, 0x40056264, 0x400624b4 + 16 * 27, 0] ++ replicate 12 0 ++ [0]
      -- One timed wait on flag 28 returned -50; the named row of 28 shows it.
      flagTimedOut = [0, 1 .|. 28 `shiftL` 16] ++ replicate 12 0 ++ [0x4, 0, 1, 1 .|. 1 `shiftL` 16] ++ replicate 8 0 ++ [0x31475046]
      flagless = replicate 26 0 ++ [0]
      flagField = fmap (L.unpack . encode) . stateFieldOf "flag" seedSlot
  expect "a gate task waiting on a flag is a decoded field, not a cause"
    (fmap (\text -> contains "\"blocked_on_flag\":28" text && contains "\"causes\":[]" text)
      (semaphoreField (k4 onFlag flagless)) == Just True)
  expect "a -50 from a timed flag wait names the flag timeout counter"
    (fmap (\text -> contains "\"causes\":[\"flag-timeout-a:28\"]" text && contains "\"timeouts\":1" text)
      (flagField (k4 (replicate 45 0) flagTimedOut)) == Just True)
  expect "without the flag page magic the flag counters name no cause"
    (fmap (contains "\"causes\":[]") (flagField (k4 (replicate 45 0) (init flagTimedOut ++ [0]))) == Just True)
  let k5 helper = layoutSlot 17 0x540 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x3c0 `div` 4 - 1) 0 ++ replicate 45 0 ++ replicate 27 0 ++ helper)
      -- Task 73 (the fifth gate row) was last released (helper 1) from return address 0xb19234 at tick 900.
      released = [5, 0, 0, 0, 0, 5] ++ replicate 7 0 ++ replicate 8 0 ++ [0xb19234 .|. 1 `shiftL` 24, 900, 0x31475048]
      -- One release found a null wait-block pointer.
      nullWait = replicate 11 0 ++ [1, 0] ++ replicate 10 0 ++ [0x31475048]
      helperField = fmap (L.unpack . encode) . stateFieldOf "helper" seedSlot
  expect "a gate task's last helper operation is a decoded field, not a cause"
    (fmap (\text -> contains "\"helper\":\"release\"" text && contains "\"tick\":900" text && contains "\"causes\":[]" text)
      (helperField (k5 released)) == Just True)
  expect "a null wait block at release names the helper anomaly"
    (fmap (contains "\"causes\":[\"helper-wait-block-null-a:1\"]") (helperField (k5 nullWait)) == Just True)
  expect "without the helper page magic the helper counters name no cause"
    (fmap (contains "\"causes\":[]") (helperField (k5 (init nullWait ++ [0]))) == Just True)
  expect "a K4 startup-state block has no helper fields" (stateFieldOf "helper" seedSlot (k4 (replicate 45 0) flagless) == Nothing)
  let k6 ownFirst = layoutSlot 14 0x568 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x3c0 `div` 4 - 1) 0 ++ replicate 45 0 ++ replicate 27 0 ++ replicate 24 0 ++ ownFirst)
      -- Build 7, 300 core-0 +0x1618 calls, the lock held by core 1's image-4 critical pair at nesting 1.
      held = [7, 300, 150, 70, 0x22, 1, 0, 0, 1, 0x3150464f]
      ownFirstField = fmap (L.unpack . encode) . stateFieldOf "own_first" seedSlot
  expect "the own-first counts and the lock holder decode"
    (fmap (\text -> contains "\"core_index_calls\":300" text && contains "\"global_lock_holder\":\"critical-core1\"" text
      && contains "\"nested_critical\":1" text) (ownFirstField (k6 held)) == Just True)
  expect "without the own-first page magic the counts read 0 and the lock is still sampled"
    (fmap (\text -> contains "\"core_index_calls\":0" text && contains "\"global_lock\":\"0x22\"" text)
      (ownFirstField (k6 (init held ++ [0]))) == Just True)
  expect "a K5 startup-state block has no own-first fields" (stateFieldOf "own_first" seedSlot (k5 released) == Nothing)
  let k7a tasks = layoutSlot 7 0x5d4 2 7 10 [] [] (0, 0, [])
        (0x31425453 : replicate (0x3c0 `div` 4 - 1) 0 ++ replicate 45 0 ++ replicate 27 0 ++ replicate 24 0 ++ replicate 10 0 ++ tasks)
      -- 40 wakes readied a sleeper and 3 set the bit; slot 72's (the sixth row's) last service a +0x2c wake that
      -- queued.
      asleep = [0x31504b54, 7] ++ replicate 15 0 ++ [0x2c .|. 2 `shiftL` 16, 0, 0, 0, 0, 0, 40, 3, 0, 0]
      tasksField = fmap (L.unpack . encode) . stateFieldOf "task_services" seedSlot
  expect "a gate task's last K7a service and outcome decode"
    (fmap (\text -> contains "{\"last_service\":\"wake\",\"outcome\":\"queued\",\"slot\":72}" text
      && contains "\"wakes_readied\":40" text) (tasksField (k7a asleep)) == Just True)
  expect "without the task page magic the counters read 0 and the rows are still decoded"
    (fmap (\text -> contains "\"wakes_readied\":0" text && contains "\"last_service\":\"none\"" text) (tasksField (k7a (0 : drop 1 asleep))) == Just True)
  expect "a K6 startup-state block has no task-service fields" (stateFieldOf "task_services" seedSlot (k6 held) == Nothing)
  -- K7a's counter pages in memory: each word reads as its physical address through either alias and each page's magic
  -- sits at its start; the VFP owner word and the two exception class words hold their own values.
  let magics = [(0xb18000, 0x31475051), (0xb1a000, 0x31475053), (0xb1e000, 0x31475046), (0xb20000, 0x31475048),
        (0xb20100, 0x3150464f), (0xb20200, 0x31504b54)]
      stockWords = [(0x4dad4, 0xffffffff), (0x4004f118, 0x11), (0x400df0d8, 0x22)]
      layout = RowLayout 0xb20800 0xb20804 0xb20a00 0xe1c 0xffc
        [(0x40b18000, 0x40b18810), (0x40b1a000, 0x40b1a920), (0x40b1e000, 0x40b1e880), (0x40b20000, 0x40b20c00),
         (0x4dad4, 0x4dad8), (0x4004f118, 0x4004f11c), (0x400df0d8, 0x400df0dc)]
      tableOf pages controls = either error id (buildTable layout pages controls)
      memoryWith table address
        | address == uncached .|. layoutTable layout = tableGroups table
        | Just word <- lookup address stockWords = word
        | otherwise = let physical = address .&. 0x3fffffff in fromMaybe physical (lookup physical magics)
      span' read' start bytes = [read' (start + 4 * i) | i <- [0 .. bytes `div` 4 - 1]]
      memory = memoryWith (tableOf k7aPages [])
      -- The gate-channel samples, last error, named semaphores, gate-task waits and critical words.
      sampled = [0x5000 + i | i <- [0 .. 35]]
      -- The STB1 block K7a's encoder writes from the same memory and samples.
      legacy = 0x31425453 : replicate (0x370 `div` 4 - 1) 0
        ++ span' memory 0xb183d8 32 ++ span' memory 0xb187d8 32 ++ take 3 sampled ++ [memory 0xb18000]
        ++ span' memory 0xb1a4e8 32 ++ span' memory 0xb1a8f8 32 ++ take 28 (drop 3 sampled) ++ [memory 0xb1a000]
        ++ span' memory 0xb1e008 56 ++ span' memory 0xb1e058 48 ++ [memory 0xb1e000]
        ++ span' memory 0xb2000c 52 ++ span' memory 0xb20044 40 ++ [memory 0xb20000]
        ++ span' memory 0xb20104 16 ++ drop 31 sampled ++ [memory 0xb20100]
        ++ span' memory 0xb20200 0x6c
      -- The STB2 block: the same samples at their STB2 offsets, @skipped@, then the table's rows as the copier fills them.
      rowsBlock pages skipped = let table = tableOf pages [] in 0x32425453 : replicate (0x370 `div` 4 - 1) 0
        ++ sampled ++ [skipped] ++ concat [span' (memoryWith table) address bytes | Row address bytes <- tableRows table]
      legacySlot = layoutSlot 7 0x5d4 2 7 10 [] [] (0, 0, []) legacy
      tableSlot pages skipped = layoutSlot 7 0x5e4 2 7 10 [] [] (0, 0, []) (rowsBlock pages skipped)
      pageFields = ["queue", "semaphore", "flag", "helper", "own_first", "task_services"]
      field name slot' = stateFieldOf name seedSlot slot'
      withWords = [page | page <- k7aPages, pageName page /= "own_first"] ++ [exceptionWords]
      text = fmap (L.unpack . encode)
      k7aPages = take 6 catalog
  expect "the K7a table's rows fill 472 of the state block's 480 bytes"
    (rowsBudget layout (tableRows (tableOf k7aPages [])) == (472, 480))
  expect "an STB2 block decodes every counter page's fields as the STB1 block from the same memory"
    (all (\name -> field name (tableSlot k7aPages 0) == field name legacySlot && field name legacySlot /= Nothing) pageFields)
  expect "the decoded pages are present"
    (fmap (contains "\"page\":true") (text (field "task_services" (tableSlot k7aPages 0))) == Just True)
  expect "a page the table omits reads absent and the later pages still decode"
    (fmap (contains "\"page\":false") (text (field "queue" (tableSlot (drop 1 k7aPages) 0))) == Just True
      && all (\name -> field name (tableSlot (drop 1 k7aPages) 0) == field name legacySlot) (drop 1 pageFields))
  expect "the exception words decode in table order after the counter pages"
    (fmap (\value -> contains "\"vfp_owner_a\":\"0xffffffff\"" value && contains "\"vfp_never_trapped_a\":true" value
      && contains "\"exception_class_a\":\"0x11\"" value && contains "\"exception_class_b\":\"0x22\"" value)
      (text (field "exception_words" (tableSlot withWords 0))) == Just True
      && all (\name -> field name (tableSlot withWords 0) == field name legacySlot) (filter (/= "own_first") pageFields))
  expect "a table without the exception words has no exception-word fields" (field "exception_words" (tableSlot k7aPages 0) == Nothing)
  expect "the skipped-row count decodes"
    (fmap (contains "\"skipped\":1") (text (field "journal_rows" (tableSlot k7aPages 1))) == Just True)
  expect "an STB1 block has no table fields" (field "journal_rows" legacySlot == Nothing)
  let refusal pages controls = either id (const "") (buildTable layout pages controls)
  expect "a table past the state block's space is refused"
    (contains "the state block holds 480" (refusal k7aPages [Row 0x40b20200 12]))
  expect "K7a's pages with the exception words exceed K7a's state block"
    (contains "fill 484 bytes" (refusal (k7aPages ++ [exceptionWords]) []))
  expect "a page row outside the file service's windows is refused"
    (contains "windows" (refusal [page { pageStart = 0xae0000 } | page <- take 1 k7aPages] []))
  expect "a page row at its cached address is refused"
    (contains "windows" (refusal [page { pageRead = 0 } | page <- take 1 k7aPages] []))
  expect "a control row outside the windows is kept" (refusal k7aPages [Row 0xae0000 4] == "")
  -- KD1: K7a's pages, the exception words, K7b's and K8's pages, the core-1 settled record head and the witness block,
  -- in a slot whose keep-first ring holds 52 records. Memory holds K7b's LAST for counter 4 (priority-lost) on slot 34
  -- with value 9, K8's control count 21, a settled third sample with its predicted CRC and a fired test terminal.
  let kd1Layout = layout { layoutRows = 0xe1c - 11 * 16, layoutWindows = layoutWindows layout ++ [(0x40a5b040, 0x40a5b050), (0x40adc004, 0x40adc008), (0x4089f824, 0x4089f828)] }
      kd1Groups = take 11 catalog
      kd1Words = [ (0x40b20300, 0x3150434c), (0x40b20308, 4 .|. (33 * 56) `shiftL` 5 .|. 9 `shiftL` 18), (0x40b20320, 1)
                 , (0x40b20500, 0x31505943), (0x40b20580, 21)
                 , (0x40a5b040, 0x34523143), (0x40a5b044, 1300), (0x40a5b048, 0x8003), (0x40a5b04c, 0x504daec1)
                 , (0x40b20600, 0x314e5457), (0x40b2061c, 196), (0x40b20638, 0xf), (0x40b20644, 0x00a01234) ]
      kd1Table = either error id (buildTable kd1Layout kd1Groups [])
      kd1Memory address = fromMaybe (memoryWith kd1Table address) (lookup address kd1Words)
      kd1Block = 0x32425453 : replicate (0x370 `div` 4 - 1) 0 ++ sampled ++ [0]
        ++ concat [span' kd1Memory address bytes | Row address bytes <- tableRows kd1Table]
      kd1Slot = capacitySlot 52 7 (0x404 + 672) 2 7 10 [] [] (0, 0, []) kd1Block
  expect "KD1's table fills 648 of the 656 bytes a 53-record keep-first ring leaves"
    (rowsBudget kd1Layout (tableRows kd1Table) == (648, 656))
  expect "KD1's table does not fit beside a 64-record keep-first ring"
    (contains "fill 648 bytes" (either id (const "") (buildTable kd1Layout { layoutRows = 0xe1c } kd1Groups [])))
  expect "K7b's stall span names the last call's counter, task and value"
    (fmap (\value -> contains "\"last_counter\":\"priority-lost\"" value && contains "\"last_slot\":34" value
      && contains "\"last_value\":9" value && contains "\"priority-lost\":1" value) (text (field "lifecycle" kd1Slot)) == Just True)
  expect "K8's control count decodes" (fmap (contains "\"control\":21") (text (field "cyclic" kd1Slot)) == Just True)
  expect "the core-1 third settled sample matches its prediction"
    (fmap (\value -> contains "\"sample\":3" value && contains "\"matches_body_prediction\":true" value)
      (text (field "core1_regions" kd1Slot)) == Just True)
  expect "the witness block decodes the fired test terminal and the word at the arm"
    (fmap (\value -> contains "\"fired\":true" value && contains "\"lamp_stores\":196" value
      && contains "\"diagnostic_at_arm\":\"0xa01234\"" value) (text (field "witness" kd1Slot)) == Just True)
  expect "K7a's pages still decode beside KD1's groups"
    (all (\name -> field name kd1Slot /= Nothing) pageFields)
  -- KD2: every current group but RT1's in a slot whose keep-first ring holds 52 records, memory as in KD1's slot. K7c entered 31
  -- creates and published 30, the last of them slot 58; the create of slot 59 entered and never returned; one create
  -- met a live record. K9's last call inserted slot 72 at priority 6. K10's last switch left slot 59's record from an
  -- IRQ exit. The IRQ vector's longest wait was 3 wraps on core 1's critical pair; a scheduler acquire reached the lamp
  -- code on a word 0xb22124.
  let kd2Words entered =
        [ (0x40b20408, 31), (0x40b2040c, 30 `shiftL` 16 .|. 58)
        , (0x40b20410, 1 `shiftL` 24 .|. entered), (0x40b20414, 1 `shiftL` 24 .|. 58), (0x40b20418, 1 `shiftL` 24), (0x40b2041c, 0)
        , (0x40b20b08, 1 .|. (71 * 56) `shiftL` 5 .|. 6 `shiftL` 18), (0x40b20a08, 3 `shiftL` 24 .|. (0x05ff0c + 58 * 56))
        , (0x40b20680, 3 `shiftL` 24 .|. 0x22), (0x40b20684, 0), (0x40b20688, 255 `shiftL` 24 .|. 0xb22124)
        , (0x40b2068c, 2 `shiftL` 24 .|. 0x22), (0x40b20690, 1), (0x40b20694, 3 `shiftL` 16 .|. 0x82)
        , (0x40b20bf8, 18 `shiftL` 24 .|. 0x2c), (0x40b20bfc, 2 `shiftL` 24 .|. 1 `shiftL` 23 .|. 0x69d048 `div` 4)
        , (0x40adc004, 4), (0x4089f824, 0x40) ]
      kd2Layout keepFirst = kd1Layout { layoutRows = 0xe1c - (64 - keepFirst) * 16 }
      kd2Groups = filter ((`notElem` ["helper_check", "journal_copies", "vectors"]) . pageName) currentGroups
      kd2Table = either error id (buildTable (kd2Layout 52) kd2Groups [])
      slotOf memory' table = capacitySlot 52 7 (0x404 + 672) 2 7 10 [] [] (0, 0, []) (0x32425453 : replicate (0x370 `div` 4 - 1) 0
        ++ sampled ++ [0] ++ concat [span' memory' address bytes | Row address bytes <- tableRows table])
      kd2Memory entered address = fromMaybe (memoryWith kd2Table address) (lookup address (kd2Words entered ++ kd1Words))
      kd2Slot entered = slotOf (kd2Memory entered) kd2Table
      kd2Holds name fields = fmap (\value -> all (`contains` value) fields) (text (field name (kd2Slot 59))) == Just True
  expect "KD2's table fits the 672 bytes a 52-record keep-first ring leaves"
    (rowsBudget (kd2Layout 52) (tableRows kd2Table) == (668, 672))
  expect "KD2's table is refused beside a 53-record keep-first ring"
    (contains "fill 668 bytes" (either id (const "") (buildTable (kd2Layout 53) kd2Groups [])))
  expect "a create that entered and never returned is named in progress, with the counts and differences"
    (kd2Holds "task_records" ["\"in_progress\":true", "\"creates\":31", "\"last_created_slot\":58", "\"create_live_record\":1", "\"slot\":59"])
  expect "a returned create is not in progress"
    (fmap (contains "\"in_progress\":false") (text (field "task_records" (kd2Slot 58))) == Just True)
  expect "K9's last list change names its counter, task and priority"
    (kd2Holds "scheduler" ["\"last_counter\":\"insert-selected\"", "\"last_slot\":72", "\"last_priority\":6"])
  expect "K10's last switch names its reason and the task it left"
    (kd2Holds "dispatch" ["\"last_switch\":\"irq\"", "\"last_task\":\"0x40060bbc\""])
  expect "the longest waits name each site's wraps, holder and expiry"
    (kd2Holds "witness" ["\"irq_vector\":{\"expired\":false,\"holder\":\"0x22\",\"wraps\":3}", "\"critical_pair\":{\"expired\":false,\"holder\":\"0x0\",\"wraps\":0}"
      , "\"scheduler_acquire\":{\"expired\":true,\"holder\":\"core 0 at 0xb22124 in K7b lifecycle\",\"wraps\":255}"])
  expect "the leaf's checks of the IRQ entry name the foreign tag, the misattributed ticks and what ticks nested in"
    (kd2Holds "witness" ["\"foreign_tag\":{\"last\":\"0x22\",\"ticks\":2}", "\"misattributed_ticks\":1", "\"nested_ticks\":{\"deepest\":3,\"priorities\":[1,7]}"])
  expect "the guard's last refusal names its entry, field, core and caller"
    (kd2Holds "guard" ["\"refusals\":2", "\"last_core\":1", "\"last_caller\":\"0x69d048\"", "\"last_entry\":17", "\"last_field\":\"0x2c\""])
  expect "the backup requests stand beside their expected count"
    (kd2Holds "guard_requests" ["\"backup\":4", "\"backup_expected\":3"])
  expect "the start-up status the boot read" (kd2Holds "start_status" ["0x40"])
  let withoutBuild value = case value of
        Object o -> Object (foldr KM.delete o ["control", "longest_waits", "build", "foreign_tag", "misattributed_ticks", "nested_ticks"])
        other -> other
  expect "KD1's pages decode to the same fields without their magic, build id and control count"
    (all (\name -> fmap withoutBuild (field name (kd2Slot 59)) == fmap withoutBuild (field name kd1Slot) && field name kd1Slot /= Nothing)
      (pageFields ++ ["lifecycle", "cyclic", "core1_regions", "witness"]))
  expect "a KD2 group without a build id shows none"
    (all (\name -> fmap (contains "\"build\"") (text (field name (kd2Slot 59))) == Just False) ["own_first", "task_services", "lifecycle"])
  expect "an owned K9 group that was never called decodes as present with no call"
    (let neverCalled address = if address == 0x40b20b08 then 0 else kd2Memory 59 address
      in fmap (\value -> contains "\"page\":true" value && contains "\"called\":false" value && contains "\"last_counter\":\"none\"" value)
           (text (field "scheduler" (slotOf neverCalled kd2Table))) == Just True)
  expect "a table without K9's page has no scheduler fields"
    (let table = either error id (buildTable (kd2Layout 52) [page | page <- kd2Groups, pageName page /= "scheduler"] [])
      in field "scheduler" (slotOf (memoryWith table) table) == Nothing && field "dispatch" (slotOf (memoryWith table) table) /= Nothing)
  expect "KD1's table has none of the KD2 groups"
    (all (\name -> field name kd1Slot == Nothing) ["task_records", "scheduler", "dispatch"])
  -- RT1: KD2's table with the runtime-helper check's row appended in place.
  let rt1Table = either error id (buildTable (kd2Layout 52) (filter ((`notElem` ["journal_copies", "vectors"]) . pageName) currentGroups) [])
      tableWord table at = let offset = fromIntegral (at - layoutTable (kd2Layout 52)) in
        if offset + 4 > B.length (tableBytes table) then 0 else foldr (\i rest -> rest `shiftL` 8 .|. fromIntegral (B.index (tableBytes table) (offset + i))) 0 [0 .. 3]
      append table = appendGroup "helper_check" (layoutTable (kd2Layout 52)) (layoutTableEnd (kd2Layout 52)) 672 (tableWord table)
      tableWords = [layoutTable (kd2Layout 52), layoutTable (kd2Layout 52) + 4 .. layoutTableEnd (kd2Layout 52) - 4]
      checkSlot word = slotOf (\address -> if address == 0x40b206b0 then word else fromMaybe (memoryWith rt1Table address) (lookup address (kd2Words 59 ++ kd1Words))) rt1Table
      checkHolds word name fields = fmap (\value -> all (`contains` value) fields) (text (field name (checkSlot word))) == Just True
  expect "the appended row makes the table a build with the group makes, and fills the state block"
    (fmap (\changes -> [fromMaybe (tableWord kd2Table at) (lookup at changes) | at <- tableWords]) (append kd2Table) == Right (map (tableWord rt1Table) tableWords)
      && rowsBudget (kd2Layout 52) (tableRows rt1Table) == (672, 672))
  expect "a table that holds the row, or no space for it, is refused"
    (all (either (const True) (const False)) [append rt1Table, appendGroup "helper_check" (layoutTable (kd2Layout 52)) (layoutTableEnd (kd2Layout 52)) 668 (tableWord kd2Table)])
  expect "a passed check and probe" (checkHolds 0x3000f000 "helper_check" ["\"core0\":{\"outcome\":\"passed\"}", "\"core1\":{\"outcome\":\"passed\"}"]
    && checkHolds 0x3000f000 "thumb_probe" ["passed"])
  expect "a check that never ran is not a pass" (checkHolds 0 "helper_check" ["\"core0\":{\"outcome\":\"not run\"}"] && checkHolds 0 "thumb_probe" ["not run"])
  expect "a failure names its first helper, and a stopped check the helper it was in"
    (checkHolds 0x1028f051 "helper_check" ["\"first_failed\":\"image 4 copy_bytes\"", "\"failed_helpers\":1", "\"stopped_in\":\"loader B uidiv\""])
  expect "a failed probe is no helper failure"
    (checkHolds 0x30007000 "thumb_probe" ["failed"] && checkHolds 0x30007000 "helper_check" ["\"core0\":{\"outcome\":\"passed\"}"])
  expect "a table without the check's row says so" (text (field "helper_check" (kd2Slot 59)) == Just "\"not in the journal\"" && field "thumb_probe" (kd2Slot 59) == Nothing)
  let copiesLayout = (kd2Layout 52) { layoutWindows = (0x40b20000, 0x40b21000) : layoutWindows (kd2Layout 52) }
      regrouped drops adds = regroup copiesLayout drops adds (tableWord rt1Table)
      copiesTable = regrouped ["core1_regions"] ["journal_copies"]
      namesOf changes = [pageName page | (index, page) <- zip [0 :: Int ..] catalog, Just groups <- [lookup (layoutTable (kd2Layout 52)) changes], testBit groups index]
  expect "a group leaves the table and another joins it" (fmap namesOf copiesTable == Right (filter (/= "core1_regions") (namesOf (either (const []) id (regrouped [] []))) ++ ["journal_copies"]))
  expect "a group that is not there cannot leave, and one that is cannot join" (isLeft (regrouped ["journal_copies"] []) && isLeft (regrouped [] ["queue"]))
  expect "a table without room refuses a group" (isLeft (regrouped [] ["journal_copies"]))
  let vectorsTable = either error id (buildTable (kd2Layout 52) (filter ((/= "own_first") . pageName) kd2Groups ++ [page | page <- currentGroups, pageName page == "vectors"]) [])
      vectorsOf words' = text (field "vectors" (slotOf (\address -> fromMaybe (memoryWith vectorsTable address) (lookup address (zip [0x40b206d4, 0x40b206d8 ..] words' ++ kd2Words 59 ++ kd1Words))) vectorsTable))
      vectorsHold words' fields = fmap (\value -> all (`contains` value) fields) (vectorsOf words') == Just True
  expect "core 1's switch is asked for and has not run" (vectorsHold [2, 0, 0, 0] ["\"step\":\"core 1 asked\"", "\"core1\":{\"switched\":false}"])
  expect "core 0 switched and core 1 is in its first interrupt" (vectorsHold [3, 0x014, 0x112, 5]
    ["\"step\":\"core 0 switched\"", "\"it_returns\":5", "\"first_ended\":true,\"stage\":\"exit reached\"", "\"first_ended\":false,\"stage\":\"lock claimed\""])
  expect "a table without K6's row does not show its words as zero"
    (text (field "own_first" (slotOf (memoryWith vectorsTable) vectorsTable)) == Just "\"not in the journal\"")
  putStrLn "startup journal tests passed"
