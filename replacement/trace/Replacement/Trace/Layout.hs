-- | The schema-1 `XM1_TRACE` structure of `replacement/trace/src/lib.rs`, as bytes.
module Replacement.Trace.Layout
  ( traceMagic, panicMagic, exceptionMagic, traceSchema, traceBytes, recordBytes, coreCount
  , keepCapacity, wrapCapacity, counterCapacity, serviceBase, ownedBase, scanoutCommitCounter
  , statusOffset, statusStride, panicOffset, panicStride, coreOffset, coreStride, headBytes
  , keepOffset, wrapOffset, counterOffset, censusOffset, censusBits, censusWords, censusSecondBase, censusModalBase, uncachedAlias
  , exceptionOffset, exceptionStride, marksOffset, markStride, handlerStackBytes, handlerAlertBytes, handlerPredictedBytes
  , refusalCountsOffset, refusalOffset, refusalSlots, refusalStride, refusalBudget, refusalRegionBytes
  , siteBudget
  , Header (..), Status (..), PanicRecord (..), ExceptionRecord (..), StackMark (..), Record (..), RefusalCounts (..)
  , parseHeader, parseStatuses, parsePanics, parseExceptions, parseMarks, markName, parseRecord, parseRefusalCounts
  , isRefusalClass
  , Kind (..), kindFromByte, kindName, exceptionTypeName
  , lapOf, wrappingAccepted, counterName
  , word32At, word16At
  ) where

import Data.Bits (shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word8, Word16, Word32)

traceMagic, panicMagic, exceptionMagic, traceSchema :: Word32
traceMagic = 0x52544d58
panicMagic = 0x4e504d58
exceptionMagic = 0x58454d58
traceSchema = 1

traceBytes, recordBytes, coreCount, keepCapacity, wrapCapacity, counterCapacity, serviceBase, ownedBase :: Int
traceBytes = 0x6f00
recordBytes = 16
coreCount = 2
keepCapacity = 384
wrapCapacity = 256
counterCapacity = 512
-- Per-core counter map: direct-call stubs below `serviceBase`, bank service bodies from it,
-- owned counters from `ownedBase`.
serviceBase = 192
ownedBase = 384

-- | Owned counter 5: every display interrupt through the owned scanout commit entries
-- (`xm1_scanout_commit_zero`/`_one`, both engines; replacement/display_scanout/src/abi.rs), on the
-- interrupt's core.
scanoutCommitCounter :: Int
scanoutCommitCounter = ownedBase + 5

statusOffset, statusStride, panicOffset, panicStride, coreOffset, coreStride, headBytes :: Int
statusOffset = 0x80
statusStride = 0x40
panicOffset = 0x100
panicStride = 0x20
coreOffset = 0x140
coreStride = 0x3000
-- | Header, both status blocks and both panic records.
headBytes = coreOffset

keepOffset, wrapOffset, counterOffset :: Int -> Int
keepOffset core = coreOffset + core * coreStride
wrapOffset core = keepOffset core + keepCapacity * recordBytes
counterOffset core = wrapOffset core + wrapCapacity * recordBytes

-- | The dispatch census: per core `censusWords` words from `censusOffset`, core 0 first. Bits:
-- saclac actions from 0, saclac second-table entries from `censusSecondBase`, modal controller
-- actions from `censusModalBase` (`CensusSet` in replacement/trace/src/lib.rs).
censusOffset, censusBits, censusWords, censusSecondBase, censusModalBase :: Int
censusOffset = 0x6140
censusSecondBase = 887
censusModalBase = 961
censusBits = 7104
censusWords = (censusBits + 31) `div` 32

-- | Per-core CPU exception records (`ExceptionRecord`), core 0 first.
exceptionOffset, exceptionStride :: Int
exceptionOffset = 0x6830
exceptionStride = 0x40

-- | Stack marks (`mark` in lib.rs), 16 bytes each: core 0's and core 1's IRQ handler stacks, task
-- 43's stack, the menu engine's.
marksOffset, markStride, handlerStackBytes, handlerAlertBytes, handlerPredictedBytes :: Int
marksOffset = 0x68b0
markStride = 0x10
-- | `[0x70001000, 0x70002000)` per core, painted below the saved-SP word at 0x70001ffc:
-- `painted_use` (lib.rs) reads 4 when untouched and this, the area's size, once a nest has
-- overwritten the bottom word; a handler mark of it stops the session at once.
handlerStackBytes = 0x1000
-- | Deeper than any run: a handler mark above this at any read is UNEXPECTED (finish the read,
-- full plan once, then end the session).
handlerAlertBytes = 3072
-- | Core 0's predicted handler use: the priority-10 handler on the scanout chain at nesting level 2
-- (2,288-2,416 B seen at the body's input period; ceiling 1,712 + 32 + 784). Above it and up to
-- `handlerAlertBytes` a third level joined: reported, not a stop.
handlerPredictedBytes = 2528

data StackMark = StackMark { markUsed, markScans, markClock, markState :: Word32 } deriving (Eq, Show)

parseMarks :: B.ByteString -> [StackMark]
parseMarks bytes = [StackMark (w 0) (w 1) (w 2) (w 3) | i <- [0 .. 3], let w k = word32At bytes (i * markStride + 4 * k)]

markName :: Int -> String
markName i = case i of
  0 -> "handler-core0"
  1 -> "handler-core1"
  2 -> "task43"
  _ -> "menu-engine"
-- | Records per budgeted site, core and boot that reach the rings (`SITE_BUDGET`).
siteBudget :: Word32
siteBudget = 8

-- | The refusal area (`keep_refusals` in lib.rs): at `refusalCountsOffset` each core's claimed
-- count then each core's dropped count, at `refusalOffset` per core `refusalSlots` records; the
-- committed count is the status block's word +0x3c. It keeps the first `refusalBudget` records of
-- each refusal site per core and boot.
refusalCountsOffset, refusalOffset, refusalSlots, refusalStride, refusalRegionBytes :: Int
refusalCountsOffset = 0x68f0
refusalOffset = 0x6900
refusalSlots = 48
refusalStride = refusalSlots * recordBytes
refusalRegionBytes = refusalOffset - refusalCountsOffset + coreCount * refusalStride

refusalBudget :: Int
refusalBudget = 4

data RefusalCounts = RefusalCounts { refusalClaimed, refusalDropped :: Word32 } deriving (Eq, Show)

-- | Both cores' claimed and dropped counts from the area's first 16 bytes.
parseRefusalCounts :: B.ByteString -> [RefusalCounts]
parseRefusalCounts bytes = [RefusalCounts (word32At bytes (4 * core)) (word32At bytes (4 * (coreCount + core))) | core <- [0 .. coreCount - 1]]

-- | Kinds the crate copies to the refusal area (`refusal_class`); a budgeted site's records of any
-- kind go there too.
isRefusalClass :: Kind -> Bool
isRefusalClass kind = kind `elem` [PeerRefused, PersistRefused, Halt, HeapRefusal, CompletionTimeout, StorageUntrusted, Exception]

-- | The bit-30 view the crate writes through (MPU region 1 on both cores:
-- E-XM1-MPU-BOOT-RECORD-150, E-XM1-MPU-CORE1-REGION1-150).
uncachedAlias :: Word32 -> Word32
uncachedAlias address = address .|. 0x40000000

word32At :: B.ByteString -> Int -> Word32
word32At bytes at = sum [fromIntegral (B.index bytes (at + i)) `shiftL` (8 * i) | i <- [0 .. 3]]

word16At :: B.ByteString -> Int -> Word16
word16At bytes at = fromIntegral (B.index bytes at) .|. fromIntegral (B.index bytes (at + 1)) `shiftL` 8

data Header = Header
  { headerMagic, headerSchema, headerTotal, headerBase, headerBuildId, headerRecordBytes, headerCores
  , headerKeep, headerWrap, headerCounters, headerClockSource, headerClockHz, headerClockModulus
  , headerPanicOffset, headerCoreOffset, headerCoreStride :: Word32
  , headerHalts :: [(Word32, Word32)]
  , headerInitClock, headerCensusOffset, headerCensusBits :: Word32
  } deriving (Eq, Show)

-- | The first 0x80 bytes; refuses anything but schema 1's magic, schema and layout.
parseHeader :: B.ByteString -> Either String Header
parseHeader bytes = do
  let w i = word32At bytes (4 * i)
      count = fromIntegral (min 6 (w 16))
      header = Header (w 0) (w 1) (w 2) (w 3) (w 4) (w 5) (w 6) (w 7) (w 8) (w 9) (w 10) (w 11) (w 12) (w 13) (w 14) (w 15)
        [(w (17 + 2 * i), w (18 + 2 * i)) | i <- [0 .. count - 1]] (w 29) (w 30) (w 31)
      expected = [ (headerMagic, traceMagic, "magic"), (headerSchema, traceSchema, "schema")
                 , (headerTotal, fromIntegral traceBytes, "total bytes"), (headerRecordBytes, fromIntegral recordBytes, "record bytes")
                 , (headerCores, fromIntegral coreCount, "cores"), (headerKeep, fromIntegral keepCapacity, "keep-first capacity")
                 , (headerWrap, fromIntegral wrapCapacity, "wrapping capacity"), (headerCounters, fromIntegral counterCapacity, "counter capacity")
                 , (headerPanicOffset, fromIntegral panicOffset, "panic offset"), (headerCoreOffset, fromIntegral coreOffset, "core offset")
                 , (headerCoreStride, fromIntegral coreStride, "core stride"), (headerCensusOffset, fromIntegral censusOffset, "census offset")
                 , (headerCensusBits, fromIntegral censusBits, "census bits") ]
  if B.length bytes < 0x80 then Left "trace header is short" else Right ()
  case [name | (field, value, name) <- expected, field header /= value] of
    [] -> Right header
    names -> Left ("trace header differs from schema 1 in " ++ unwords names)

data Status = Status
  { keepClaimed, keepCommitted, keepDropped, wrapWritten, wrapActive, milestones, panics, preInitDropped, unmaskedCalls, rejectedCalls
  , storageUntrusted, storageSite, storageCommand, storageDetail, storageClock, refusalCommitted :: Word32 }
  deriving (Eq, Show)

-- | Both cores' status blocks from 0x80 bytes.
parseStatuses :: B.ByteString -> [Status]
parseStatuses bytes =
  [ Status (w 0) (w 1) (w 2) (w 3) (w 4) (w 5) (w 6) (w 7) (w 8) (w 9) (w 10) (w 11) (w 12) (w 13) (w 14) (w 15)
  | core <- [0 .. coreCount - 1], let w i = word32At bytes (core * statusStride + 4 * i) ]

data PanicRecord = PanicRecord
  { panicMagicWord, panicCount, panicClock, panicTask, panicPc, panicLr, panicLocation, panicCore :: Word32 }
  deriving (Eq, Show)

parsePanics :: B.ByteString -> [PanicRecord]
parsePanics bytes =
  [ PanicRecord (w 0) (w 1) (w 2) (w 3) (w 4) (w 5) (w 6) (w 7)
  | core <- [0 .. coreCount - 1], let w i = word32At bytes (core * panicStride + 4 * i) ]

-- | A core's first CPU exception that reached stock's dispatcher, the count of every one, and the
-- hook's state (`ExceptionRecord` in replacement/trace/src/lib.rs).
data ExceptionRecord = ExceptionRecord
  { exceptionMagicWord, exceptionCount, exceptionClock, exceptionType, exceptionPc, exceptionLr, exceptionSp
  , exceptionSpsr, exceptionFsr, exceptionFar, exceptionInstruction, exceptionCpsr, exceptionHook, exceptionActive
  , exceptionSkipped, exceptionInstalled :: Word32 }
  deriving (Eq, Show)

parseExceptions :: B.ByteString -> [ExceptionRecord]
parseExceptions bytes =
  [ ExceptionRecord (w 0) (w 1) (w 2) (w 3) (w 4) (w 5) (w 6) (w 7) (w 8) (w 9) (w 10) (w 11) (w 12) (w 13) (w 14) (w 15)
  | core <- [0 .. coreCount - 1], let w i = word32At bytes (core * exceptionStride + 4 * i) ]

-- | The `type` stock's exception dispatcher was entered with (`exception` in lib.rs).
exceptionTypeName :: Word32 -> String
exceptionTypeName kind = case kind of
  1 -> "undefined-instruction"
  2 -> "svc-report"
  3 -> "prefetch-abort"
  4 -> "data-abort"
  5 -> "reserved-vector"
  _ -> "type " ++ show kind

data Record = Record
  { recordClock :: Word32, recordSite :: Word16, recordKindByte :: Word8, recordContext :: Word8
  , recordWord0, recordWord1 :: Word32
  } deriving (Eq, Show)

parseRecord :: B.ByteString -> Record
parseRecord bytes = Record (word32At bytes 0) (word16At bytes 4) (B.index bytes 6) (B.index bytes 7) (word32At bytes 8) (word32At bytes 12)

data Kind
  = RetainedEnter | RetainedReturn | PeerPost | PeerRefused | PersistRefused | Halt | HeapRefusal | Panic
  | CompletionTimeout | Milestone | KernelPost | StorageUntrusted | Exception
  deriving (Eq, Ord, Show, Enum, Bounded)

kindFromByte :: Word8 -> Maybe Kind
kindFromByte byte
  | byte >= 1 && byte <= 13 = Just (toEnum (fromIntegral byte - 1))
  | otherwise = Nothing

kindName :: Kind -> String
kindName kind = case kind of
  RetainedEnter -> "retained-enter"
  RetainedReturn -> "retained-return"
  PeerPost -> "peer-post"
  PeerRefused -> "peer-refused"
  PersistRefused -> "persist-refused"
  Halt -> "halt"
  HeapRefusal -> "heap-refusal"
  Panic -> "panic"
  CompletionTimeout -> "completion-timeout"
  Milestone -> "milestone"
  KernelPost -> "kernel-post"
  StorageUntrusted -> "storage-untrusted"
  Exception -> "exception"

lapOf :: Integer -> Word8
lapOf index = fromIntegral ((index `div` fromIntegral wrapCapacity) .&. 1)

-- | Absolute wrapping indices still trusted: written before the count `before` and not reached by a
-- write that may have begun before the reader finished (`reached` is one past the last such index).
wrappingAccepted :: Integer -> Integer -> [Integer]
wrappingAccepted before reached = [min before (max 0 (reached - fromIntegral wrapCapacity)) .. before - 1]

-- | A counter's name by its range, when the site table does not name it.
counterName :: Int -> String
counterName index
  | index < serviceBase = "direct-call " ++ show index
  | index < ownedBase = "service-body " ++ show (index - serviceBase)
  | otherwise = "owned " ++ show (index - ownedBase)
