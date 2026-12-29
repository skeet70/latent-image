{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM, unless)
import Data.Aeson (object, (.=))
import qualified Data.ByteString as B
import Data.Bits ((.&.), (.|.), shiftL)
import Data.Char (isSpace)
import Data.Int (Int32)
import Data.List (isSuffixOf, nubBy)
import qualified Data.Map.Strict as M
import Data.Maybe (mapMaybe)
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import Emulation.Sha256 (sha256, sha256Hex)
import FujiAF.JSON (encodeCanonical)
import Numeric (readHex)
import System.Directory (makeAbsolute, removeDirectoryRecursive)
import System.Environment (getArgs, getEnv)

sink, resultAddress, callbackAddress, helperAddress, cacheAddress, bssBase, bssBytes :: Word32
sink = 0x250000
resultAddress = 0x260000
callbackAddress = 0x240000
helperAddress = 0x241000
cacheAddress = 0x242000
bssBase = 0x1460000
bssBytes = 0x2bbe40

address :: Word32 -> GuestAddress
address = GuestAddress . fromIntegral

region :: String -> Word32 -> Int -> Permission -> B.ByteString -> CaseRegion
region name base size = mkRegion (RegionId name) (address base) size

put :: B.ByteString -> (Int, B.ByteString) -> B.ByteString
put bytes (offset, value) = B.take offset bytes <> value <> B.drop (offset + B.length value) bytes

wordsAt :: Int -> [(Int, Word32)] -> B.ByteString
wordsAt size = foldl put (B.replicate size 0) . map (\(offset, value) -> (offset, word32le value))

wide :: Word32 -> Word32 -> [Word32]
wide reg value =
  [ 0xe3000000 .|. (reg `shiftL` 12) .|. ((value .&. 0xf000) `shiftL` 4) .|. (value .&. 0xfff)
  , 0xe3400000 .|. (reg `shiftL` 12) .|. (((value `div` 65536) .&. 0xf000) `shiftL` 4) .|. ((value `div` 65536) .&. 0xfff)
  ]

ret :: Word32 -> B.ByteString
ret value = assemble (wide 0 value ++ [0xe12fff1e])

branch :: Word32 -> Word32 -> Word32
branch site target = 0xea000000 .|. (fromIntegral ((toInteger target - toInteger site - 8) `div` 4) .&. 0xffffff)

data Role = Success | FinalNoticeRefused | PlainSkip | Retention | EarlyTiming | LateTiming | BssComplete | BssPartial | BssCacheLate
          | DecoderUnavailable | DecoderResetPending | DecoderNoFinal | DecoderFalseWake | DecoderWrongSize
          | WorkerFinal | WorkerOlder | WorkerCallback | WorkerBadLength deriving Eq

roleName :: Role -> String
roleName Success = "success"
roleName FinalNoticeRefused = "plain-final-notice-refused"
roleName PlainSkip = "plain-preloaded-skip"
roleName Retention = "retention"
roleName EarlyTiming = "early-timing"
roleName LateTiming = "late-timing"
roleName BssComplete = "bss-complete"
roleName BssPartial = "bss-partial"
roleName BssCacheLate = "bss-cache-late"
roleName DecoderUnavailable = "decoder-unavailable"
roleName DecoderResetPending = "decoder-reset-pending"
roleName DecoderNoFinal = "decoder-no-final"
roleName DecoderFalseWake = "decoder-false-wake"
roleName DecoderWrongSize = "decoder-wrong-size"
roleName WorkerFinal = "worker-final-cycle"
roleName WorkerOlder = "worker-older-prefix"
roleName WorkerCallback = "worker-callback-only"
roleName WorkerBadLength = "worker-bad-prefix-length"

workerRole :: Role -> Bool
workerRole role = role `elem` [WorkerFinal, WorkerOlder, WorkerCallback, WorkerBadLength]

skipImage5, decodeImage5, image5, shortPolicy, finishDecoder :: Role -> Bool
skipImage5 role = role `elem` [BssComplete, BssPartial, BssCacheLate]
decodeImage5 role = role `elem` [DecoderUnavailable, DecoderResetPending, DecoderWrongSize] || finishDecoder role
finishDecoder role = role == DecoderNoFinal || role == DecoderFalseWake
image5 role = skipImage5 role || decodeImage5 role
shortPolicy role = role == Retention || role == DecoderUnavailable

command :: Role -> Word32
command role = if image5 role then 0 else 3

createChannel, createTask, sendMessage, callback, progressTrace :: B.ByteString
createChannel = assemble $
  wide 12 sink ++ [0xe58c0000, 0xe5912000, 0xe58c2004, 0xe5912004, 0xe58c2008, 0xe3a00000, 0xe12fff1e]
createTask = assemble $
  wide 12 sink ++ concat [[0xe5902000 + offset, 0xe58c2020 + offset] | offset <- ([0,4..24] :: [Word32])] ++ [0xe3a00000, 0xe12fff1e]
sendMessage = assemble $
  wide 12 sink ++
  [0xe58c0050, 0xe5912000, 0xe58c2054, 0xe5912004, 0xe58c2058, 0xe5913008] ++
  concat [[0xe5932000 + offset, 0xe58c2060 + offset] | offset <- ([0,4] :: [Word32])] ++
  [0xe3a00000, 0xe12fff1e]
receiveMessage :: Role -> B.ByteString
receiveMessage role
  | workerRole role = assemble $
      wide 12 sink ++ [0xe59c30e0, 0xe2833001, 0xe58c30e0, 0xe3530001, 0x13e00031, 0x112fff1e]
      ++ wide 3 (if role == WorkerCallback then 0x5f3c6f01 else 0x5f3c6f00)
      ++ [0xe5813000, if role `elem` [WorkerBadLength, WorkerCallback] then 0xe3a03008 else 0xe3a03004,
          0xe5813004, 0xe5912008]
      ++ wide 3 (if role == WorkerOlder then 0xc0000 else 0x360000)
      ++ [0xe5823000, 0xe3a03000, 0xe5823004, 0xe3a00000, 0xe12fff1e]
  | otherwise = assemble $
      wide 12 sink ++
      [0xe58c0080, 0xe58c2084, 0xe59c2054, 0xe5812000, 0xe3a02008, 0xe5812004, 0xe5913008] ++
      concat [[0xe59c2060 + offset, 0xe5832000 + offset] | offset <- ([0,4] :: [Word32])] ++
      [0xe3a00000, 0xe12fff1e]
callback = assemble $ wide 12 sink ++ [0xe59c30a0, 0xe2833001, 0xe58c30a0, 0xe58c00a4, 0xe58c10a8, 0xe12fff1e]
progressTrace = assemble $
  wide 12 sink ++ [0xe59c30d8, 0xe2833001, 0xe58c30d8, 0xe12fff1e]
overlayNotice :: Role -> B.ByteString
overlayNotice role = assemble $
  wide 12 sink ++ [0xe58c00d0, 0xe58c10d4, 0xe5922000, 0xe58c20b4, 0xe59c30b0, 0xe2833001, 0xe58c30b0]
  ++ [if role == FinalNoticeRefused then 0xe3e00031 else 0xe3a00000, 0xe12fff1e]
clockMask :: Role -> B.ByteString
clockMask role = assemble $
  wide 12 0xfff91000 ++ [0xe59c3000, 0xe2833001, 0xe58c3000, 0xe3a00000] ++
  case role of
    Retention -> [0xe12fff1e]
    DecoderResetPending -> wide 12 0xfff43000 ++ [0xe59c3000, 0xe3530000, 0x112fff1e]
                         ++ wide 12 sink ++ [0xe59c30c0, 0xe2833001, 0xe58c30c0, 0xe3530008, 0x312fff1e]
                         ++ wide 12 0x400c0800 ++ wide 3 3001 ++ [0xe58c3000, 0xe12fff1e]
    _ -> resetResponse ++ bssDeadline ++ wide 12 0x916528 ++ [0xe59c3000, 0xe3530002, 0x112fff1e, 0xe3a03000] ++
         timing ++ decoderReadTime ++ wide 12 0xfff52004 ++ [0xe58c3000, 0xe12fff1e]
  where
    resetResponse
      | finishDecoder role || role == DecoderWrongSize = wide 12 0xfff43000 ++ [0xe59c3000, 0xe3530000, 0x03a03001, 0x058c3000]
      | otherwise = []
    decoderReadTime
      | finishDecoder role || role == DecoderWrongSize = wide 12 0x400c0800 ++ wide 3 1500 ++ [0xe58c3000, 0xe3a03000]
      | otherwise = []
    bssDeadline
      | role == BssPartial = wide 12 bssBase ++ [0xe59c3000, 0xe3530000, 0x1a000004]
                          ++ wide 12 0x400c0800 ++ wide 3 3001 ++ [0xe58c3000]
      | otherwise = []
    channel = wide 12 0xfff52880 ++ [0xe59c2004, 0xe3120001]
    timing = case role of
      EarlyTiming -> channel ++ [0x13a03c01]
      -- The sixth block crosses the first stock progress extent at 0xc0000.
      LateTiming -> channel ++ [0x03a03c01, 0xe59c2024]
                    ++ wide 1 0x411a0000 ++ [0xe1520001, 0x13a03000]
      _ -> []

cacheSweep :: Role -> B.ByteString
cacheSweep role
  | skipImage5 role = assemble $
      wide 12 (bssBase + bssBytes - 4) ++ [0xe59c3000, 0xe3530000, 0x112fff1e]
      ++ wide 12 sink ++ [0xe59c30c4, 0xe2833001, 0xe58c30c4]
      ++ (if role == BssCacheLate then wide 12 0x400c0800 ++ wide 3 3001 ++ [0xe58c3000] else [])
      ++ [0xe12fff1e]
  | otherwise = assemble [0xe12fff1e]

waitSemaphore :: Role -> B.ByteString
waitSemaphore role
  | decodeImage5 role = assemble $
      [0xe3500048, 0xe3a00000, 0x112fff1e] ++ wide 12 sink ++ [0xe58c10b8, 0xe3a03001, 0xe58c30bc]
      ++ (if role == DecoderNoFinal
        then wide 12 0xfff43004 ++ [0xe59c3000, 0xe3530002, 0x112fff1e]
          ++ wide 12 0x400c0800 ++ wide 3 3001 ++ [0xe58c3000, 0xe3e00031]
        else [0xe3e00031 | role == DecoderUnavailable])
      ++ [0xe12fff1e]
  | otherwise = ret 0

stubBodies :: Role -> [(Word32, B.ByteString)]
stubBodies role =
  [ (0x724cdc, createChannel)
  , (0x725dd8, createTask)
  , (0x72503c, sendMessage)
  , (0x725318, receiveMessage role)
  , (0x723cb8, ret 60)
  , (0x724b68, waitSemaphore role)
  , (0x724c00, ret 0)
  , (0x657114, ret 0x230000)
  , (0x6571a0, ret 0x230100)
  , (0x657184, ret (if skipImage5 role || role == PlainSkip then 1 else 0))
  , (0x73b760, overlayNotice role)
  , (0x723ce8, ret 0)
  , (0x6499d0, ret 0)
  , (0x649c4c, assemble [0xe3a03001, 0xe5813000, 0xe3a00000, 0xe12fff1e])
  , (0x64e918, assemble [0xe3a03001, 0xe5823000, 0xe3a00000, 0xe12fff1e])
  , (callbackAddress, callback)
  , (helperAddress, clockMask role)
  , (cacheAddress, cacheSweep role)
  ]

lowStubs :: B.ByteString
lowStubs = foldl put (B.replicate 0x1000 0)
  [ (0x08c, progressTrace)
  , (0x188, assemble [0xe12fff1e])
  , (0x560, word32le (branch 0x42560 helperAddress))
  , (0x568, assemble [0xe12fff1e])
  , (0x634, word32le (branch 0x42634 cacheAddress))
  ]

parseWord :: String -> Maybe Word32
parseWord text = case readHex text of
  [(value, rest)] | all isSpace rest && value <= (0xffffffff :: Integer) -> Just (fromIntegral value)
  _ -> Nothing

textFunctions :: FilePath -> Word32 -> Word32 -> IO [(GuestAddress, Word32)]
textFunctions path start end = do
  rows <- lines <$> readFile path
  let parse row = case words row of
        [a, z, kind, _] | kind `elem` ["t", "T"] -> do
          base <- parseWord a
          size <- parseWord z
          if size > 0 && base >= start && base + size <= end then Just (address base, size) else Nothing
        _ -> Nothing
  pure (nubBy (\(left, _) (right, _) -> left == right) (mapMaybe parse rows))

runtimeBounds :: FilePath -> IO (Word32, Word32, Word32, Word32, Word32)
runtimeBounds path = do
  symbols <- parseSymbols ["__fixed_body_start", "__fixed_body_end", "__fixed_bss_start", "__fixed_bss_end", "xm1_loading_qualification_drive"] path
  let word name = guestWord (symbolAddress symbols name)
      (_, entryBytes) = functionSymbol symbols "xm1_loading_qualification_drive"
  pure (word "__fixed_body_start", word "__fixed_body_end", word "__fixed_bss_start", word "__fixed_bss_end", entryBytes)

prepareFixture :: Role -> FilePath -> FilePath -> IO (CaseSpec, Word32, (Int, Int, Int, Int))
prepareFixture role bodyPath symbolsPath = do
  body <- B.readFile bodyPath
  (bodyStart, bodyEnd, bssStart, bssEnd, _) <- runtimeBounds symbolsPath
  unless (bodyStart + fromIntegral (B.length body) == bodyEnd && bssStart >= bodyEnd && bssEnd >= bssStart)
    (fail "loading runtime body/BSS bounds differ")
  symbols <- parseSymbols ["xm1_loading_qualification_drive", "xm1_loading_qualification_worker", "xm1_loading_task",
    "XM1_LOADING_DEADLINE_CALLS", "XM1_LOADING_ENVELOPES", "XM1_LOADING_PLAIN_NOTICE", "XM1_LOADING_PLAIN_FINAL_OFFER"] symbolsPath
  bodyFunctions <- textFunctions symbolsPath bodyStart bodyEnd
  let entry = guestWord (symbolAddress symbols (if workerRole role then "xm1_loading_qualification_worker" else "xm1_loading_qualification_drive"))
      taskEntry = guestWord (symbolAddress symbols "xm1_loading_task")
      deadlineCalls = guestWord (symbolAddress symbols "XM1_LOADING_DEADLINE_CALLS")
      envelopes = guestWord (symbolAddress symbols "XM1_LOADING_ENVELOPES")
      notice = guestWord (symbolAddress symbols "XM1_LOADING_PLAIN_NOTICE")
      finalOffer = guestWord (symbolAddress symbols "XM1_LOADING_PLAIN_FINAL_OFFER")
      stubs = [(address stubBase, fromIntegral (B.length bytes)) | (stubBase, bytes) <- stubBodies role]
      lowFunctions = [(address 0x4208c, fromIntegral (B.length progressTrace)), (address 0x42188, 4), (address 0x42560, 4), (address 0x42568, 4), (address 0x42634, 4)]
      fixture = fixtureTemplate role body bodyStart bssStart bssEnd entry (bodyFunctions ++ stubs ++ lowFunctions)
  unless (deadlineCalls >= bssStart && deadlineCalls + 4 <= bssEnd && envelopes >= bssStart && envelopes + 9 * 24 <= bssEnd
          && notice >= bssStart && notice + 8 <= bssEnd && finalOffer >= bssStart && finalOffer + 4 <= bssEnd)
    (fail "deadline counter, envelopes or plain notice leave runtime BSS")
  pure (fixture, taskEntry, (fromIntegral (deadlineCalls - bssStart), fromIntegral (envelopes - bssStart),
    fromIntegral (notice - bssStart), fromIntegral (finalOffer - bssStart)))
  where
    fixtureTemplate role' body bodyStart bssStart bssEnd entry functions = CaseSpec
      { caseId = "loading-runtime-" ++ roleName role'
      , caseProvenance = "Synthetic bounded RTOS and synchronous-copy host fixture around the actual linked ARM loading runtime. The case executes configured startup, Sender envelope construction, Receiver decode, NativeProducer/NandReadPorts stop/drain/publication and the legacy callback. External quiescence is explicit artifact policy."
      , caseExclusion = "Host-only conditional synchronous-copy/quiescence fixture; not physical NAND quiescence evidence, reset reachability or a production deadline value."
      , caseEntry = address entry
      , caseExit = address 0x100000
      , caseRegions = [region "return" 0x100000 8 ReadExecute (assemble [0xe320f000, 0xe320f000]),
          region "body" bodyStart (fromIntegral (B.length body)) ReadExecute body,
          region "bss" bssStart (fromIntegral (bssEnd - bssStart)) ReadWrite B.empty,
          region "low-stubs" 0x42000 0x1000 ReadExecute lowStubs] ++
          [region ("stub-" ++ show index) baseAddress (B.length bytes) ReadExecute bytes | (index, (baseAddress, bytes)) <- zip [(0::Int)..] (stubBodies role')] ++
          [region "skip-table" 0x4000 0x1000 ReadWrite (wordsAt 0x1000 [(0x310, 0)]),
           region "boot-header" 0x4061c000 0x1000 ReadWrite (wordsAt 0x1000 [(0x00c, 0x4061c184), (0x188, 0x4310)]),
           region "descriptor" 0x230000 0x1000 (if workerRole role' then ReadWrite else ReadOnly) (wordsAt 0x1000
             (if image5 role' then [(0,5),(4,0xbf1a00),(8,0x4f1e60),(12,0x1460000),(16,0x2bbe40),(20,0x2c0000),(24,0x2e0000)]
              else [(0,6),(4,0x1100000),(8,0x360000),(12,0),(16,0),(20,0x5a0000),(24,0x360000),(0x100,0x230200),(0x104,0x1100000),(0x108,0x360000)]
                ++ [(0x200,0),(0x204,0x1100000),(0x208,0xac5a0),(0x210,earlyOverlayReady),(0x214,0x44),
                    (0x218,2),(0x21c,0x11c0000),(0x220,0x1cca0),(0x228,earlyOverlayReady),(0x22c,0x46),
                    (0x230,3),(0x234,0x11e0000),(0x238,0x26a5e0),(0x244,0x47),(0x248,0xffffffff)])),
           region "sink" sink 0x1000 ReadWrite B.empty, region "result" resultAddress 0x1000 ReadWrite B.empty,
           region "stack" 0x300000 0x20000 ReadWrite B.empty,
           if image5 role' then region "destination" 0x43e40000 0x2e0000 ReadWrite
             (if finishDecoder role' || role' == DecoderWrongSize
               then wordsAt 28 [(0,if role' == DecoderWrongSize then 0x4f1e5f else 0x4f1e60),(4,28),(12,0x4000),(16,4)] else B.empty)
             else region "destination" 0x1100000 0x360000 ReadWrite B.empty,
           region "decoder" 0xfff43000 0x1000 ReadWrite (wordsAt 0x1000 [(0,1),(0x88,0x1234)]),
           region "service-semaphores" 0x817000 0x1000 ReadWrite B.empty, region "controller-tag" 0x812000 0x1000 ReadWrite B.empty,
           region "task-state" 0x914000 0x1000 ReadWrite (wordsAt 0x1000 [(0x834, if workerRole role' then 0x360000 else 0)]),
           region "nand-state" 0x916000 0x1000 ReadWrite B.empty,
           region "done" 0x944000 0x1000 ReadWrite B.empty, region "mailbox" 0x957000 0x1000 ReadWrite B.empty,
           region "kernel-root" 0x96b000 0x1000 ReadWrite B.empty,
           region "core0" 0x400c0000 0x1000 ReadWrite (wordsAt 0x1000 [(0x804,17)]),
           region "counter" 0xfff91000 0x1000 ReadWrite B.empty, region "nand" 0xfff52000 0x1000 ReadWrite B.empty,
           region "handle-counter" 0x409c2000 0x1000 ReadWrite B.empty, region "critical-count" 0x40a0f000 0x1000 ReadWrite B.empty,
           region "nand-clock-gate" 0xfff88000 0x1000 ReadWrite B.empty, region "device-enable" 0x941000 0x1000 ReadWrite B.empty]
          ++ [region "image5-bss" (bssBase - 16) size ReadWrite (B.replicate size 0xa5)
             | skipImage5 role' || finishDecoder role', let size = fromIntegral bssBytes + 32]
      , caseFunctions = functions
      , caseInitial = (if workerRole role' then [(R0,resultAddress),(R1,0x230240),(R2,0),(R3,0)]
                       else [(R0,command role'),(R1,callbackAddress),(R2,0x12345678),(R3,resultAddress)])
                      ++ [(Sp,0x320000),(Lr,0x100000),(Cpsr,0x13)] ++ [(reg,0) | reg <- [R4 .. R12]]
      , caseExpectedStatus = Returned, caseExpectedRegisters = [(R0,0)], caseExpectedMemory = [], caseIgnoredMemory = []
      , caseCp14Identity = Nothing, caseKernel = Just (KernelCase (InstructionLimit 16000000) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
      }
      where earlyOverlayReady = if role' == FinalNoticeRefused || workerRole role' then 1 else 0

data ResidentControl = ResidentControl
  { controlName :: String
  , controlStatus :: RunnerStatus
  , controlWords :: [(Int, Int32)]
  , selectionInputs :: Maybe SelectionInputs
  }

data SelectionInputs = SelectionInputs { initialAuxiliary :: Word32, initialFont :: Word32, fontEnabled :: Bool }

data BoundaryTag = FixedBlock | AdjustmentDefault | AdjustmentThird | AdjustmentFirst | AdjustmentFourth
                 | AdjustmentSecond | AdjustmentFifth | AdjustmentTemplate | ReadCurrentTask | ReleasePost | ReleaseSleep
                 | IndexedSpare | IndexedTable
                 | ScratchAcquire | ScratchRelease | ProfileBlocks | TemplateBlocks
  deriving (Eq, Enum, Bounded, Show)

data BoundaryObservation = BoundaryObservation
  { boundaryTag :: BoundaryTag
  , boundaryRequest :: Word32
  , boundaryEntered :: Word32
  , boundaryHandback :: Maybe (Word32, Word32)
  , boundaryArguments :: [Word32]
  }

data BoundaryReceipt = BoundaryReceipt Word32 Bool (Maybe (Word32, Bool)) [BoundaryObservation]

decodeBoundaryReceipt :: B.ByteString -> Either String BoundaryReceipt
decodeBoundaryReceipt bytes = do
  schema <- case B.length bytes of
    384 -> Right 1
    544 -> Right 2
    1312 -> Right 3
    _ -> Left "Task60 boundary receipt must be 384 bytes (v1), 544 bytes (v2) or 1312 bytes (v3)"
  let word = readWordAt bytes
      overflow = word 4
      gate = word 8
      gateRequest = word 12
      offsets = [32,64..B.length bytes-32]
      (active, empty) = span ((/= 0) . word) offsets
  unless (word 0 == schema && overflow <= 1 && gate <= 2 && (gate == 0 || gateRequest /= 0)
          && all ((== 0) . word) ([16,20,24,28] ++ empty)
          && (overflow == 0 || (null empty && all ((== 2) . (.&. 0xff) . word) active)))
    (Left "invalid Task60 boundary receipt header or slot sequence")
  rows <- forM active $ \at -> do
    let publication = word at
        phase = publication .&. 0xff
        tag = fromIntegral (publication `div` 256) - 1
        request = word (at+4)
    let lastTag = if schema == 1 then ReleaseSleep else if schema == 2 then IndexedTable else TemplateBlocks
    unless (tag >= fromEnum (minBound :: BoundaryTag) && tag <= fromEnum lastTag
            && request /= 0 && (phase == 2 || (phase == 1 && at == last active)))
      (Left "invalid Task60 boundary record")
    pure (BoundaryObservation (toEnum tag) request (word (at+8))
      (if phase == 1 then Nothing else Just (word (at+12), word (at+16))) (map (word . (at+)) [20,24,28]))
  pure (BoundaryReceipt schema (overflow == 1) (if gate == 0 then Nothing else Just (gateRequest, gate == 2)) rows)

receiptJSON :: BoundaryReceipt -> B.ByteString
receiptJSON (BoundaryReceipt schema overflow gate rows) = encodeCanonical $ object
  [ "schema" .= schema, "overflow" .= overflow
  , "template" .= fmap (\(request,taken) -> object ["request_id" .= request, "selected" .= taken]) gate
  , "records" .= map record rows ]
  where
    record row = object
      [ "call" .= show (boundaryTag row), "request_id" .= boundaryRequest row
      , "entered_tick" .= boundaryEntered row, "arguments" .= boundaryArguments row
      , "returned_tick" .= fmap fst (boundaryHandback row), "raw_r0" .= fmap snd (boundaryHandback row)
      , "status" .= (if boundaryTag row == ReadCurrentTask then Nothing
                    else fmap (fromIntegral . snd) (boundaryHandback row) :: Maybe Int32) ]

data TransactionControl = TransactionControl
  { templateByte :: Maybe Word32
  , boundaryOverflow :: Bool
  , expectedGate :: Maybe (Word32, Bool)
  , expectedBoundaries :: [(BoundaryTag, Word32, Maybe Int32, [Word32])]
  , expectedPorts :: [[Word32]]
  }

residentWaitControls :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
residentWaitControls runner bodyPath symbolsPath output = do
  body <- B.readFile bodyPath
  symbols <- parseSymbols ["__resident_body_start", "__resident_body_end", "__resident_bss_start", "__resident_bss_end",
    "xm1_resident_wait_control", "__resident_boundary_receipt_start", "__resident_boundary_receipt_end",
    "xm1_resident_boundary_receipt_uncached"] symbolsPath
  let word name = guestWord (symbolAddress symbols name)
      start = word "__resident_body_start"
      end = word "__resident_body_end"
      bss = word "__resident_bss_start"
      bssEnd = word "__resident_bss_end"
      entry = word "xm1_resident_wait_control"
      receipt = word "__resident_boundary_receipt_start"
      receiptEnd = word "__resident_boundary_receipt_end"
      receiptUncached = word "xm1_resident_boundary_receipt_uncached"
  unless (end == start + fromIntegral (B.length body) && bss >= end && bssEnd > bss
          && entry >= start && entry < end && receipt >= bss && receiptEnd == receipt + 384 && receiptEnd <= bssEnd
          && receiptUncached == receipt .|. 0x40000000)
    (fail "resident wait control link bounds differ")
  functions <- textFunctions symbolsPath start end
  let cases =
        [ ("interleaved", [(0,0),(1,0),(2,0),(4,0),(5,0),(6,0),(7,0),(8,1),(9,0x13579),(10,0),
              (11,0),(12,0),(13,0),(14,3),(15,3),(16,7),(17,1),(18,8),(19,-2),(20,1),(22,0),(23,1)], Just cold)
        , ("wait-refused", [(0,0),(1,0),(2,-17),(3,0),(6,0),(8,1),(9,0x13579),(14,2),(15,1),(22,0),(23,1)], Nothing)
        , ("expires-after-copy", [(0,0),(1,-3),(3,0x12345678),(6,0),(14,1),(15,2),(16,7),(17,1),(19,-4),(20,0),(21,0),(22,0),(23,1)], Nothing)
        , ("signal-refused", [(0,0),(1,0),(2,0),(6,-17),(8,1),(9,0x13579),(10,0),(14,1),(15,1),(19,0),(20,0),(21,0),(22,0),(23,1)], Nothing)
        , ("producer-refused", [(0,0),(1,0),(2,0),(6,0),(8,1),(9,0x13579),(10,1),(14,1),(15,1),(19,0),(20,1),(21,-255),(22,0),(23,0)], Nothing)
        , ("not-preloaded", [(0,-30),(14,0),(15,0),(22,0),(23,0)], Nothing)
        ] :: [(String, [(Int, Int32)], Maybe SelectionInputs)]
      cold = SelectionInputs 4 3 False
      fontMiss = cold {fontEnabled = True}
      auxRead = [0x5c,3,0x5bc000,0]
      regionRead = [0xaa,1,0x39c000,0]
      fontRead = [0xc6,11,0x3bc000,0]
      overlayRead = [0xd5,1,0x45c000,0]
      resourceTwo = [0x14,2,0x130000,1]
      resourceThree = [0x1f,1,0x3bc000,1]
      selection name input aux font status operations lookups =
        let ok = status == 0
            fixed = zip [0..11] [0,0,0,0,if ok then 0 else 1,status,1,0,aux,font,if ok then 1 else 0,fromIntegral (length operations)]
            transfers = zip [12..19] (take 8 (concat operations ++ repeat 0))
            sections = (20, fromIntegral (length lookups)) : zip [21..22] (take 2 (lookups ++ repeat 0))
         in ResidentControl name Returned (fixed ++ transfers ++ sections ++ [(23,0)]) (Just input)
      waitControls = map (\(name, expected, inputs) ->
        (ResidentControl name Returned expected inputs,
          if name == "producer-refused" then Just (transaction Nothing False Nothing (release 1 (-19) Nothing) packet) else Nothing)) cases
      selectionControls = map (, Nothing)
        [ selection "auxiliary-miss" cold 0 3 0 [auxRead] []
           , selection "auxiliary-hit" cold {initialAuxiliary = 0} 0 3 0 [] []
           , selection "auxiliary-refusal" cold 4 3 (-17) [auxRead] []
           , selection "region-no-font" cold 4 3 0 [regionRead] []
           , selection "region-font-miss" fontMiss 4 2 0 [fontRead,regionRead] []
           , selection "region-font-refusal" fontMiss 4 2 (-17) [fontRead] []
           , selection "region-font-hit" fontMiss {initialFont = 2} 4 2 0 [regionRead] []
           , selection "region-out-of-range" cold 4 3 (-30) [] []
           , selection "last-overlay" cold 4 3 0 [overlayRead] []
           , selection "overlay-out-of-range" cold 4 3 (-30) [] []
           , selection "both-sections" cold 4 3 0 [resourceTwo,resourceThree] [2,3]
           , selection "first-section-refusal" cold 4 3 (-17) [resourceTwo] [2]
           , selection "second-section-refusal" cold 4 3 (-19) [resourceTwo,resourceThree] [2,3]
        , ResidentControl "missing-section" InstructionBudget [(0,0),(1,0),(11,0),(20,1),(21,2)] (Just cold)
        ]
      transaction = TransactionControl
      complete status = zip [0..7] [0,0,0,0,if status == 0 then 0 else 1,status,1,0] ++ [(10,if status == 0 then 1 else 0)]
      transactions name disposition resultWords contract = (ResidentControl name disposition resultWords (Just cold), Just contract)
      fixedReceipt = (FixedBlock, 1, Just (-23), [0xd9,0,0x0290c800])
      adjustment =
        [ (AdjustmentDefault, 1, Just (-7), [0x002b6800,0x76800,280742])
        , (AdjustmentThird, 1, Just 0, [0x00624940,0x3b4940,0])
        , (AdjustmentFirst, 1, Just 0, [0x0038c840,0x11c840,13])
        , (AdjustmentFourth, 1, Just (-19), [0x00628ba8,0x3b8ba8,29])
        , (AdjustmentSecond, 1, Just 0, [0x0052b8e0,0x2bb8e0,83])
        , (AdjustmentFifth, 1, Just 0, [0x006331b0,0x3c31b0,110])
        ]
      adjustmentPorts = zipWith (\tag (_,_,_,args) -> tag:args) [2..] adjustment
      templateArgs = [0x00273000,0x3000,0x3f000]
      template = (AdjustmentTemplate, 1, Just (-27), templateArgs)
      packetArgs = [0x643b7400,0x73b378,0]
      packet = [10:packetArgs]
      release ident postStatus sleep =
        [(ReadCurrentTask, ident, Just 59, [0,0,0]), (ReleasePost, ident, Just postStatus, packetArgs)]
        ++ [(ReleaseSleep, ident, Just result, [0,0,0]) | result <- maybe [] pure sleep]
      controls = waitControls ++ selectionControls ++
        [ transactions "fixed-zero-count-refusal" Returned (complete (-23) ++ zip [11..15] [1,0xd9,0,0x0290c800,1])
            (transaction Nothing False Nothing [fixedReceipt] [[1,0xd9,0,0x0290c800]])
        , transactions "adjustment-flag-two" Returned (complete 0)
            (transaction (Just 2) False (Just (1,False)) adjustment adjustmentPorts)
        , transactions "adjustment-flag-one" Returned (complete 0)
            (transaction (Just 1) False (Just (1,True)) (adjustment ++ [template]) (adjustmentPorts ++ [8:templateArgs]))
        , transactions "adjustment-no-handback" InstructionBudget [(0,0),(1,0),(3,0),(4,0),(10,0)]
            (transaction (Just 1) False Nothing
              (take 2 adjustment ++ [(AdjustmentFirst, 1, Nothing, [0x0038c840,0x11c840,13])]) (take 3 adjustmentPorts))
        , transactions "release-sleep-refusal" Returned (complete (-18))
            (transaction Nothing False Nothing (release 1 0 (Just (-18))) (packet ++ [[11,0,0,0]]))
        , transactions "receipt-saturation" Returned (complete (-255))
            (transaction (Just 1) True (Just (1,True)) (adjustment ++ [template] ++ release 2 (-19) Nothing ++ release 3 (-19) Nothing)
              (adjustmentPorts ++ [8:templateArgs] ++ concat (replicate 3 packet)))
        , (ResidentControl "contended" Returned
            [(0,0),(1,0),(2,0),(3,0),(4,0),(5,-18),(8,2),(9,0x2468),(10,0),(14,3)] Nothing, Nothing)
        ]
      configurationRegions enabled =
        [ region "configuration-pointer" 0x96ca50 4 ReadWrite (word32le 0x240000)
        , region "initial-configuration" 0x240000 0x2904 ReadWrite
            (put (wordsAt 0x2904 [(0x244,3-enabled)]) (0x28e0,B.pack [3,2,1,5,0,0]))
        , region "reloaded-configuration" 0x270000 0x2904 ReadWrite
            (foldl put (wordsAt 0x2904 [(0x244,enabled)])
              [(0x28e6,B.pack [1,0,0,1]),(0x28ec,B.pack [9,0,0,10]),
               (0x28f8,B.pack [2,0,0,3]),(0x28fe,B.pack [17,0,0,7])])
        ]
      selectionRegions input =
        [ region "selection-cache" 0x82857c 0x27c ReadWrite
            (wordsAt 0x27c [(0,initialFont input),(0x278,initialAuxiliary input)])
        , region "selection-tables" 0x7c8db0 0x2fc ReadOnly (wordsAt 0x2fc
            [(0,0xb80000),(4,3),(8,0x5bc000),(0x1bc,0x1540000),(0x1c0,1),(0x1c4,0x39c000),
             (0x234,0x1aa0000),(0x238,1),(0x23c,0x45c000),(0x2c8,2),
             (0x2ec,0x18c0000),(0x2f0,11),(0x2f4,0x3bc000),(0x2f8,if fontEnabled input then 1 else 0)])
        , region "resource-descriptors" 0x230000 56 ReadOnly (wordsAt 56
            [(4,0x130000),(20,0x280020),(24,0x20001),(32,0x3bc000),(48,0x3e0000),(52,0x20000)])
        ]
      expectedMemory control contract =
        (if controlStatus control == InstructionBudget then [(RegionId "busy", word32le 1), (RegionId "latches", B.replicate 36 0)] else [])
        ++ [ (RegionId "retained-ports", let observed = B.concat (map word32le (concat (expectedPorts checked)))
                                        in observed <> B.replicate (256-B.length observed) 0)
           | checked <- maybe [] pure contract ]
      fixture role (control, contract) = CaseSpec
        { caseId = "resident-task60-" ++ controlName control
        , caseProvenance = "Linked resident Task60 actor with synthetic queue delivery, retained transaction, semaphore and clock ports."
        , caseExclusion = "Controlled callbacks, descriptors and retained transaction results, not RTOS scheduling or NAND evidence."
        , caseEntry = address entry, caseExit = address 0x100000
        , caseRegions = [region "return" 0x100000 4 ReadExecute (word32le 0xe320f000),
            region "body" start (B.length body) ReadExecute body,
            region "bss" bss (fromIntegral (bssEnd-bss)) ReadWrite B.empty,
            region "result" resultAddress 96 ReadWrite B.empty,
            region "stack" 0x300000 0x20000 ReadWrite B.empty,
            region "semaphores" 0x817700 36 ReadWrite (wordsAt 36 [(28,0x53)]),
            region "latches" 0x944440 36 ReadWrite B.empty,
            region "busy" 0x957600 4 ReadWrite B.empty,
            region "boundary-receipt" receiptUncached 384 ReadWrite B.empty,
            region "retained-ports" sink 256 ReadWrite B.empty,
            region "tick" 0x400c0800 4 ReadWrite B.empty,
            region "counter" 0xfff91000 4 ReadWrite B.empty] ++ maybe [] selectionRegions (selectionInputs control)
            ++ maybe [] configurationRegions (contract >>= templateByte)
        , caseFunctions = functions
        , caseInitial = [(R0,role),(R1,resultAddress),(R2,0),(R3,0),(Sp,0x320000),(Lr,0x100000),(Cpsr,0x13)] ++ [(reg,0) | reg <- [R4 .. R12]]
        , caseExpectedStatus = controlStatus control
        , caseExpectedRegisters = [(R0,0) | controlStatus control == Returned]
        , caseExpectedMemory = expectedMemory control contract
        , caseIgnoredMemory = []
        , caseCp14Identity = Nothing, caseKernel = Just (KernelCase (InstructionLimit 200000) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
        }
      specs = zipWith fixture [0..] controls
  work <- getEnv "XM1_RUN_WORK"
  batch <- writeBatchWithProfile Resource8 (work ++ "/resident-waits.cases") specs
  observed <- loadObservedBatch runner batch
  let results = zipWith (\(control, contract) (_, observation) ->
        let bytes = regionBytesOf observation (RegionId "result")
            mismatches = [(index,want,actual) | (index,want) <- controlWords control, let actual = readWordAt bytes (index*4), fromIntegral want /= actual]
            memoryMismatches = [ident | (ident, want) <- expectedMemory control contract, regionBytesOf observation ident /= want]
            boundaryError = case contract of
              Nothing -> Nothing
              Just expected -> case decodeBoundaryReceipt (regionBytesOf observation (RegionId "boundary-receipt")) of
                Left message -> Just message
                Right (BoundaryReceipt _ overflow gate rows) ->
                  let observedRows = [(boundaryTag row, boundaryRequest row, fmap (fromIntegral . snd) (boundaryHandback row), boundaryArguments row) | row <- rows]
                   in if overflow == boundaryOverflow expected && gate == expectedGate expected && observedRows == expectedBoundaries expected
                        then Nothing else Just (show (overflow, gate, observedRows))
            status = nativeStatus observation
            heldState = if status == InstructionBudget
              then Just (object ["busy" .= readWordAt (regionBytesOf observation (RegionId "busy")) 0,
                                 "latches" .= map (readWordAt (regionBytesOf observation (RegionId "latches"))) [0,4..32]])
              else Nothing
            ok = status == controlStatus control && null mismatches && null memoryMismatches && boundaryError == Nothing
        in (ok, object ["case" .= controlName control, "passed" .= ok, "status" .= runnerStatusLabel status,
          "mismatches" .= mismatches, "memory_mismatches" .= map show memoryMismatches, "boundary_error" .= boundaryError, "hold" .= heldState,
          "words" .= map (readWordAt bytes) [0,4..92],
          "engine_error" .= show (nativeEngineError observation)])) controls observed
      passed = length observed == length controls && all fst results
  B.writeFile output (encodeCanonical (object ["passed" .= passed, "body_sha256" .= sha256Hex (sha256 body), "results" .= map snd results]))
  unless passed (fail "resident Task60 linked controls differ")

-- | The stock addresses the staged resident loader calls in the cases, and the fixture's services there.
stagedServices :: [(Word32, String)]
stagedServices =
  [ (0x42560, "xm1_lower_read_clock_mask"), (0x42568, "xm1_lower_read_clock_restore"), (0x657184, "xm1_loading_mode")
  , (0x723cb8, "xm1_loading_current_task"), (0x723ce8, "xm1_loading_delay"), (0x7240c8, "xm1_loading_sleep")
  , (0x724b68, "xm1_loading_wait_reserved"), (0x724c00, "xm1_loading_signal_reserved"), (0x724cdc, "xm1_loading_create_channel")
  , (0x72503c, "xm1_loading_send_message"), (0x725318, "xm1_loading_receive_message"), (0x725dd8, "xm1_loading_create_task") ]

-- | The staged resident loader's own bytes: a sender another task holds, a command that failed and was posted again, and
-- one time limit over both waits.
stagedWaits :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stagedWaits runner bodyPath symbolsPath fixturePath fixtureSymbolsPath output = do
  body <- B.readFile bodyPath
  code <- B.readFile fixturePath
  names <- map last . filter (not . null) . map words . lines <$> readFile symbolsPath
  let bounds = ["__resident_body_start", "__resident_body_end", "__resident_bss_start", "__resident_bss_end", "xm1_resident_boundary_receipt_uncached"]
      entries = ["xm1_loading_startup", "xm1_loading_legacy_request", "xm1_loading_legacy_cancel"]
        ++ [name | suffix <- ["6native12receive_once", "15SENDER_BORROWED"], name <- names, suffix `isSuffixOf` name]
      fixtureBounds = ["__staged_fixture_start", "__staged_fixture_end", "__staged_fixture_bss_start", "__staged_fixture_bss_end", "xm1_staged_wait"]
  symbols <- parseSymbols (bounds ++ entries) symbolsPath
  fixture <- parseSymbols (fixtureBounds ++ map snd stagedServices) fixtureSymbolsPath
  let word table name = guestWord (symbolAddress table name)
      start = word symbols "__resident_body_start"
      end = word symbols "__resident_body_end"
      bss = word symbols "__resident_bss_start"
      bssEnd = word symbols "__resident_bss_end"
      receipt = word symbols "xm1_resident_boundary_receipt_uncached"
      codeStart = word fixture "__staged_fixture_start"
      codeEnd = word fixture "__staged_fixture_end"
      codeBss = word fixture "__staged_fixture_bss_start"
      codeBssEnd = word fixture "__staged_fixture_bss_end"
      entry = word fixture "xm1_staged_wait"
  unless (length entries == 5 && end == start + fromIntegral (B.length body) && codeEnd == codeStart + fromIntegral (B.length code))
    (fail "staged loader or fixture bounds differ")
  bodyFunctions <- textFunctions symbolsPath start end
  codeFunctions <- textFunctions fixtureSymbolsPath codeStart codeEnd
  let services = [(at, word32le (branch at (word fixture name))) | (at, name) <- stagedServices]
      cases =
        [ ("contended", [(0,0),(1,0),(2,1),(3,3),(4,1),(5,1),(6,0x2468),(7,1),(9,0),(10,3)])
        , ("posted-again", [(0,0),(1,0),(2,1),(3,1),(4,2),(5,0),(7,1),(10,1)])
        , ("one-limit", [(0,0),(1,-3),(2,2),(3,2),(4,1),(5,0),(7,0),(8,3000),(10,2)])
        ] :: [(String, [(Int, Int32)])]
      spec role (name, _) = CaseSpec
        { caseId = "staged-task60-" ++ name
        , caseProvenance = "The staged resident Task60 body with synthetic queue delivery, semaphore, delay and clock at stock's addresses."
        , caseExclusion = "One thread of control: the fixture stands in for the other task and for the scheduler."
        , caseEntry = address entry, caseExit = address 0x100000
        , caseRegions =
            [ region "return" 0x100000 4 ReadExecute (word32le 0xe320f000), region "body" start (B.length body) ReadExecute body
            , region "bss" bss (fromIntegral (bssEnd-bss)) ReadWrite B.empty, region "boundary-receipt" receipt 384 ReadWrite B.empty
            , region "fixture" codeStart (B.length code) ReadExecute code
            , region "fixture-bss" codeBss (fromIntegral (codeBssEnd-codeBss)) ReadWrite B.empty
            , region "entries" 0x230000 20 ReadOnly (B.concat (map (word32le . word symbols) entries))
            , region "result" resultAddress 64 ReadWrite B.empty, region "stack" 0x300000 0x20000 ReadWrite B.empty
            , region "semaphores" 0x817700 36 ReadWrite (wordsAt 36 [(28,0x53)]), region "latches" 0x944440 36 ReadWrite B.empty
            , region "busy" 0x957600 4 ReadWrite B.empty
            , region "tick" 0x400c0800 4 ReadWrite B.empty, region "counter" 0xfff91000 4 ReadWrite B.empty ]
            ++ [region ("service-" ++ show index) at 4 ReadExecute bytes | (index, (at, bytes)) <- zip [(0::Int)..] services]
        , caseFunctions = bodyFunctions ++ codeFunctions ++ [(address at, 4) | (at, _) <- services]
        , caseInitial = [(R0,role),(R1,0x230000),(R2,resultAddress),(R3,0),(Sp,0x320000),(Lr,0x100000),(Cpsr,0x13)] ++ [(reg,0) | reg <- [R4 .. R12]]
        , caseExpectedStatus = Returned, caseExpectedRegisters = [(R0,0)], caseExpectedMemory = [], caseIgnoredMemory = []
        , caseCp14Identity = Nothing, caseKernel = Just (KernelCase (InstructionLimit 200000) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
        }
  work <- getEnv "XM1_RUN_WORK"
  batch <- writeBatchWithProfile Resource8 (work ++ "/staged-waits.cases") (zipWith spec [0..] cases)
  observed <- loadObservedBatch runner batch
  let results = zipWith (\(name, expected) (_, observation) ->
        let bytes = regionBytesOf observation (RegionId "result")
            mismatches = [(index,want,actual) | (index,want) <- expected, let actual = readWordAt bytes (index*4), fromIntegral want /= actual]
            ok = nativeStatus observation == Returned && null mismatches
        in (ok, object ["case" .= name, "passed" .= ok, "status" .= runnerStatusLabel (nativeStatus observation), "mismatches" .= mismatches,
          "words" .= map (readWordAt bytes) [0,4..40], "engine_error" .= show (nativeEngineError observation)])) cases observed
      passed = length observed == length cases && all fst results
  B.writeFile output (encodeCanonical (object ["passed" .= passed, "body_sha256" .= sha256Hex (sha256 body), "results" .= map snd results]))
  unless passed (fail "staged Task60 waits differ")

main :: IO ()
main = do
  args <- getArgs
  case args of
    ["--resident-boundary-receipt", path] -> B.readFile path >>= either fail (B.putStr . receiptJSON) . decodeBoundaryReceipt
    [runner, "--resident-waits", body, symbols, output, "--native-jobs", "1"] ->
      residentWaitControls runner body symbols output
    [runner, "--staged-waits", body, symbols, fixture, fixtureSymbols, output, "--native-jobs", "1"] ->
      stagedWaits runner body symbols fixture fixtureSymbols output
    [runner, successBody, successSymbols, retentionBody, retentionSymbols, output, "--native-jobs", "1"] -> do
      let roles = [Success, FinalNoticeRefused, PlainSkip, Retention, EarlyTiming, LateTiming, BssComplete, BssPartial, BssCacheLate,
                   DecoderUnavailable, DecoderResetPending, DecoderNoFinal, DecoderFalseWake, DecoderWrongSize]
          workerRoles = [WorkerFinal, WorkerOlder, WorkerCallback, WorkerBadLength]
      prepared <- forM (roles ++ workerRoles) $ \role -> do
        let (body, symbols) = if shortPolicy role then (retentionBody, retentionSymbols) else (successBody, successSymbols)
        prepareFixture role body symbols
      let specs = [spec | (spec, _, _) <- prepared]
      work <- getEnv "XM1_RUN_WORK"
      batch <- writeBatchWithProfile Resource8 (work ++ "/loading-runtime.cases") specs
      observed <- loadObservedBatch runner batch
      runnerBytes <- B.readFile runner
      root <- makeAbsolute output
      results <- forM (zip3 roles prepared (map snd observed)) $ \(role, (spec, taskEntry, (deadlineOffset, envelopeOffset, noticeOffset, offerOffset)), observation) -> do
        let memory name = regionBytesOf observation (RegionId name)
            completion = [readWordAt (memory "result") offset | offset <- [0,4..28]]
            transport = [readWordAt (memory "sink") offset | offset <- [0,4..8]]
            task = [readWordAt (memory "sink") offset | offset <- [0x20,0x28,0x2c,0x30]]
            message = [readWordAt (memory "sink") offset | offset <- [0x50,0x54,0x58]]
            payload = [readWordAt (memory "sink") offset | offset <- [0x60,0x64]]
            cmd = command role
            envelope = [readWordAt (memory "bss") (envelopeOffset + fromIntegral cmd * 24 + offset) | offset <- [0,4..20]]
            callbackWords = [readWordAt (memory "sink") offset | offset <- [0xa0,0xa4,0xa8]]
            retained = role == Retention
            published = role `elem` [Success, FinalNoticeRefused, PlainSkip, EarlyTiming, BssComplete]
            expectedCompletion = case role of
              Retention -> [3,1,3,0,0,0,0,0x6200]
              LateTiming -> [1,1,3,10,0,0xa0000,0,1]
              PlainSkip -> [0,1,3,0,0,0x360000,0,2]
              BssComplete -> [0,1,0,0,0,0x2e0000,0,2]
              BssPartial -> [1,1,0,0,0,0x2e0000,0,0xe200]
              BssCacheLate -> [1,1,0,0,0,0x2e0000,0,0xe200]
              DecoderUnavailable -> [3,1,0,0xffffffce,0,0,0,1]
              DecoderResetPending -> [3,1,0,0,0,0,0,0xc2]
              DecoderNoFinal -> [3,1,0,0,0,0x2e0000,0,0xc2]
              DecoderFalseWake -> [3,1,0,0,0,0x2e0000,0,3]
              DecoderWrongSize -> [3,1,0,0,0,0x20000,0,0x53]
              _ -> [0,1,3,0,0,0x360000,0,0]
            expectedCallback = [1,0x12345678,if published then 0 else 1]
            state = readWordAt (memory "nand-state") 0x528
            expectedTimeoutCounts = if shortPolicy role then 2 * 3000 else 30000 * 3000
            handle = readWordAt (memory "nand-state") 0x538
            token = readWordAt (memory "nand-state") 0x540
            done = readWordAt (memory "done") (0x440 + fromIntegral cmd * 4)
            busy = readWordAt (memory "mailbox") 0x600
            progressWords = [readWordAt (memory "sink") 0xb0, readWordAt (memory "sink") 0xb4]
            progressHighWater = readWordAt (memory "task-state") 0x834
            progressTraces = readWordAt (memory "sink") 0xd8
            progressMessage = [readWordAt (memory "sink") 0xd0, readWordAt (memory "sink") 0xd4]
            notice = [readWordAt (memory "bss") noticeOffset, readWordAt (memory "bss") (noticeOffset + 4)]
            finalOffer = readWordAt (memory "bss") offerOffset
            (expectedAttempts, expectedHighWater) = case role of
              FinalNoticeRefused -> (1,0x360000)
              LateTiming -> (0,0xa0000)
              _ | image5 role || retained -> (0,0)
                | otherwise -> (22,0x360000)
            (expectedMessage, expectedOffset) = if expectedAttempts == 0 then ([0,0],0) else ([0x6f00,4],0x360000)
            expectedNotice = [expectedOffset, if role == FinalNoticeRefused then 0xffffffce else 0]
            progressOk = progressWords == [expectedAttempts,expectedOffset] && progressHighWater == expectedHighWater
              && progressMessage == expectedMessage && progressTraces == expectedAttempts * 2 && notice == expectedNotice && finalOffer == expectedOffset
              && readWordAt (memory "descriptor") 0x240 == 0
            dmaDestination = readWordAt (memory "nand") 0x8a4
            deadlineCalls = readWordAt (memory "bss") deadlineOffset
            lifecycle = if retained then state == 2 && handle /= 0 && token == 0 else state == 0 && handle == 0 && token == 0
            expectedBusy = if retained || decodeImage5 role then 1 else 0
            expectedDone = if published then 1 else 0
            finalDestination
              | finishDecoder role || skipImage5 role = 0x44100000
              | role == DecoderWrongSize = 0x43e40000
              | decodeImage5 role || role == PlainSkip = 0
              | otherwise = 0x41440000
            reset = readWordAt (memory "decoder") 0
            decoderStatus = readWordAt (memory "decoder") 0x88
            decoderStart = readWordAt (memory "decoder") 4
            decoderEnable = readWordAt (memory "decoder") 0x8c
            streamTimeout = readWordAt (memory "sink") 0xb8
            streamSeen = readWordAt (memory "sink") 0xbc == 1
            streamPoll = [streamTimeout, if streamSeen then 1 else 0]
            decoderControl = case role of
              DecoderUnavailable -> streamSeen && streamTimeout == 0 && reset == 1 && decoderStatus == 0x1234
              DecoderWrongSize -> streamSeen && decoderStart == 0
              DecoderResetPending -> streamSeen && streamTimeout > 0 && streamTimeout <= 29990 && reset == 0 && decoderStatus == 0x1234
              _ | finishDecoder role -> decoderStart == 2 && decoderEnable == 1 && streamSeen
                    && streamTimeout > 0 && streamTimeout <= 14990
              _ -> True
            bssMemory = memory "image5-bss"
            bss = B.take (fromIntegral bssBytes) (B.drop 16 bssMemory)
            (cleared, uncleared) = B.span (== 0) bss
            cacheSweeps = readWordAt (memory "sink") 0xc4
            bssControl
              | finishDecoder role = B.all (== 0xa5) bssMemory && cacheSweeps == 0
              | not (skipImage5 role) = True
              | otherwise = B.take 16 bssMemory == B.replicate 16 0xa5
              && B.drop (16 + fromIntegral bssBytes) bssMemory == B.replicate 16 0xa5
              && if role == BssPartial
                   then not (B.null cleared) && not (B.null uncleared) && B.all (== 0xa5) uncleared && cacheSweeps == 0
                   else B.null uncleared && cacheSweeps == 1
            passed = nativeStatus observation == Returned && completion == expectedCompletion && callbackWords == expectedCallback
              && transport == [60,48,16] && task == [60,4,0xc00,taskEntry] && message == [60,0x3c3c4c00 + cmd,8] && payload == [1,cmd]
              && take 2 envelope == [1,1] && envelope !! 4 == callbackAddress && envelope !! 5 == 0x12345678
              -- Fixture tick cell is 0, so now is the polled counter; the deadline is now + timeout * 3000 counts.
              && envelope !! 3 == 0 && envelope !! 2 >= expectedTimeoutCounts && envelope !! 2 < expectedTimeoutCounts + 1000000
              && lifecycle && busy == expectedBusy && done == expectedDone && progressOk && deadlineCalls == 1
              && (retained || dmaDestination == finalDestination) && decoderControl && bssControl
        pure (passed, object ["case" .= caseId spec, "passed" .= passed, "status" .= runnerStatusLabel (nativeStatus observation),
          "completion_words" .= completion, "transport_words" .= transport, "task_words" .= task, "message_words" .= message,
          "payload_words" .= payload, "envelope_words" .= envelope, "callback_words" .= callbackWords, "progress_words" .= progressWords,
          "plain_high_water" .= progressHighWater, "plain_trace_calls" .= progressTraces, "plain_message" .= progressMessage,
          "plain_notice" .= notice, "plain_final_offer" .= finalOffer, "plain_final_extent_done" .= readWordAt (memory "descriptor") 0x240,
          "state" .= state, "handle" .= handle, "dma_destination" .= dmaDestination,
          "token" .= token, "done" .= done, "busy" .= busy, "deadline_calls" .= deadlineCalls,
          "decoder_reset" .= reset, "decoder_status" .= decoderStatus, "decoder_stream_poll" .= streamPoll,
          "decoder_start" .= decoderStart, "decoder_enable" .= decoderEnable,
          "bss_cleared_bytes" .= (if skipImage5 role then B.length cleared else 0), "bss_cache_sweeps" .= cacheSweeps,
          "stop_registers" .= [(show register, value) | (register, value) <- M.toList (nativeRegisters observation)],
          "engine_error" .= show (nativeEngineError observation)])
      let workerResults = flip map (zip3 workerRoles (drop (length roles) specs) (drop (length roles) (map snd observed))) $ \(role, spec, observation) ->
            let words' = [readWordAt (regionBytesOf observation (RegionId "result")) offset | offset <- [0,4..20]]
                status = if role == WorkerBadLength then 0xffffffe2 else 0
                operation = case role of
                  WorkerBadLength -> 0
                  WorkerCallback -> 0x6f01
                  _ -> 0x6f00
                returned = if role == WorkerFinal then 0x07360000 else 0
                passed = nativeStatus observation == Returned && words' == [status,operation,0,0xffffffce,0,returned]
            in (passed, object ["case" .= caseId spec, "passed" .= passed, "receive_and_cycle_words" .= words'])
          verdicts = results ++ workerResults
      successBytes <- B.readFile successBody
      retentionBytes <- B.readFile retentionBody
      B.writeFile root (encodeCanonical (object ["schema" .= (1::Int), "passed" .= all fst verdicts,
        "runner_sha256" .= sha256Hex (sha256 runnerBytes), "success_body_sha256" .= sha256Hex (sha256 successBytes),
        "retention_body_sha256" .= sha256Hex (sha256 retentionBytes), "results" .= map snd verdicts,
        "scope" .= ("conditional-host-synchronous-copy-and-explicit-quiescence" :: String)]))
      unless (length workerResults == length workerRoles && all fst verdicts) (fail ("loading runtime native qualifier differs: " ++ root))
      removeDirectoryRecursive (work ++ "/loading-runtime.cases")
      putStrLn "linked ARM loading, timing, drain, BSS completion and decoder admission cases pass"
    _ -> fail "usage: loading-runtime-native RUNNER SUCCESS_BIN SUCCESS_SYMBOLS RETENTION_BIN RETENTION_SYMBOLS REPORT --native-jobs 1"
