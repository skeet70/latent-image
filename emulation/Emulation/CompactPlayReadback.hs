{-# LANGUAGE OverloadedStrings #-}
module Emulation.CompactPlayReadback (readCompactPlay, qualifyCompactPlay, readPlayFiles, qualifyPlayFiles) where

import Data.Aeson (Value, encode, object, (.=))
import Data.Aeson.Types (Pair)
import Data.Bits ((.&.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Word (Word32)
import Emulation.BridgeClient (Bridge, exchangeLine, harness, readMemory, require)
import Emulation.PlaybackOwned (ColdPlayReceipt (..))
import EmulatorUsb (bridgeUsbApi, emulatedClock)
import FujiAF.ReadRam (mkRamWatch, ramCaptureName, runReadRam, singlePass)
import FujiAF.Routes (RouteWindow (..))
import FujiAF.Transport (ensurePrivateDirectory)
import Numeric (showHex)
import Replacement.FileService.Cold (ReceiptPlacement (..))
import Replacement.RootTask.GuardWindows (Window (..), guardWindows)
import System.FilePath ((</>))

readCompactPlay :: Bridge -> FilePath -> ReceiptPlacement -> ColdPlayReceipt -> IO Value
readCompactPlay bridge directory file play = do
  require (coldPlayReceiptBytes play == 128 && receiptBase file + receiptLength file == coldPlayReceiptStart play)
    "compact PLAY receipt extents are not adjacent"
  readReceipt bridge directory file FilesAndDecode

readPlayFiles :: Bridge -> FilePath -> ReceiptPlacement -> IO Value
readPlayFiles bridge directory file = readReceipt bridge directory file FilesOnly

data ReceiptScope = FilesOnly | FilesAndDecode

readReceipt :: Bridge -> FilePath -> ReceiptPlacement -> ReceiptScope -> IO Value
readReceipt bridge directory file scope = do
  let base = receiptBase file
      (bytes, guardEnd, qualify, extra) = case scope of
        FilesOnly -> (96, 96, qualifyPlayFiles, [ RouteWindow 4 flagWindowAddress flagWindowBytes "owned flag counters"
                                                , RouteWindow 5 helperWindowAddress helperWindowBytes "owned helper counters"
                                                , RouteWindow 6 ownFirstWindowAddress ownFirstWindowBytes "owned own-first counters"
                                                , RouteWindow 7 taskWindowAddress taskWindowBytes "owned task-service counters"
                                                , RouteWindow 8 lifecycleWindowAddress lifecycleWindowBytes "owned task lifecycle counters"
                                                , RouteWindow 9 cyclicWindowAddress cyclicWindowBytes "owned cyclic handler counters"
                                                , RouteWindow 10 core1SettledAddress core1RecordBytes "core-1 MPU regions, settled record"
                                                , RouteWindow 11 (core1SettledAddress + core1RecordBytes) core1TailBytes
                                                    "core-1 MPU regions, settled sample log, and helper check"
                                                , RouteWindow 12 witnessWindowAddress witnessWindowBytes "witness core-0 block"
                                                , RouteWindow 13 recordWindowAddress recordWindowBytes "owned task-record counters"
                                                , RouteWindow 14 dispatchWindowAddress dispatchWindowBytes "owned dispatcher counters"
                                                , RouteWindow 15 schedulerWindowAddress schedulerWindowBytes "owned scheduler-core counters" ]
                                                ++ [ RouteWindow index (fromIntegral (windowAddress w)) (windowBytes w) (windowPurpose w) | (index, w) <- zip [16 ..] guardWindows ])
        FilesAndDecode -> (224, 164, qualifyCompactPlay, [])
      alias = fromIntegral base + 0x40000000
      windows = [ RouteWindow 0 0x40aca400 32 "fixed boot header"
                , RouteWindow 1 (alias + 12) (guardEnd - 12) "PLAY terminal generations before snapshot"
                , RouteWindow 2 alias bytes "owned PLAY snapshot"
                , RouteWindow 3 (alias + 8) (guardEnd - 8) "PLAY terminal generations after snapshot" ] ++ extra
      hex address = let digits = showHex address "" in "0x" ++ replicate (8-length digits) '0' ++ digits
  require (receiptLength file == 96) "PLAY file receipt extent is not 96 bytes"
  watch <- either harness pure (mkRamWatch windows singlePass)
  ensurePrivateDirectory directory
  L.writeFile (directory </> "plan.json") (encode (object ["windows" .=
    [object ["index" .= routeWindowIndex w, "address" .= hex (routeWindowAddress w), "length" .= routeWindowBytes w,
       "purpose" .= routeWindowPurpose w] | w <- windows]]) <> "\n")
  stopped <- readMemory bridge base bytes
  boot <- readMemory bridge 0xaca400 32
  clock <- emulatedClock
  requests <- runReadRam watch clock (bridgeUsbApi (exchangeLine bridge)) directory
  captured <- traverse (\w -> B.readFile (directory </> "ram" </> (ramCaptureName 0 (routeWindowAddress w) ++ ".bin"))) windows
  case captured of
    header : before : snapshot : after : _ -> do
      require (requests == length windows && header == boot && snapshot == stopped) "PLAY USB receipt differs from the stopped image"
      result <- either harness pure (qualify (word32 boot 16) before snapshot after)
      pure (object ["requests" .= requests, "bytes" .= sum (map routeWindowBytes windows), "receipt" .= result])
    _ -> harness "PLAY USB read returned an unexpected window set"

-- | `xm1_trace_wire::flag_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
flagWindowAddress, flagWindowBytes :: Int
flagWindowAddress = 0x40b1e000
flagWindowBytes = 0x88

-- | `xm1_trace_wire::helper_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
helperWindowAddress, helperWindowBytes :: Int
helperWindowAddress = 0x40b20000
helperWindowBytes = 0xec

-- | `xm1_trace_wire::own_first_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
ownFirstWindowAddress, ownFirstWindowBytes :: Int
ownFirstWindowAddress = 0x40b20100
ownFirstWindowBytes = 0x18

-- | `xm1_trace_wire::task_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
taskWindowAddress, taskWindowBytes :: Int
taskWindowAddress = 0x40b20200
taskWindowBytes = 0xb8

-- | `xm1_trace_wire::lifecycle_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
lifecycleWindowAddress, lifecycleWindowBytes :: Int
lifecycleWindowAddress = 0x40b20300
lifecycleWindowBytes = 0x78

-- | `xm1_trace_wire::cyclic_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
cyclicWindowAddress, cyclicWindowBytes :: Int
cyclicWindowAddress = 0x40b20500
cyclicWindowBytes = 0x84

-- | `xm1_trace_wire::witness_progress` `BASE` through the uncached alias and the words of core 0's block
-- (`witness::page::core0::BYTES`, the runtime-helper check's block last); `WINDOW_BYTES` exceeds one read-ram request.
witnessWindowAddress, witnessWindowBytes :: Int
witnessWindowAddress = 0x40b20600
witnessWindowBytes = 0xd4

-- | `xm1_trace_wire::task_record_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
recordWindowAddress, recordWindowBytes :: Int
recordWindowAddress = 0x40b20400
recordWindowBytes = 0x20

-- | `xm1_trace_wire::dispatch_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
dispatchWindowAddress, dispatchWindowBytes :: Int
dispatchWindowAddress = 0x40b20a00
dispatchWindowBytes = 0x38

-- | `xm1_trace_wire::scheduler_progress` `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
schedulerWindowAddress, schedulerWindowBytes :: Int
schedulerWindowAddress = 0x40b20b00
schedulerWindowBytes = 0x50

-- | `xm1_trace_wire::core1_regions` `BASE + SETTLED` through the uncached alias, and `RECORD_BYTES`; `[SEEN, BYTES)`
-- follows, then core 1's runtime-helper check block (`witness::page::check::BYTES`).
core1SettledAddress, core1RecordBytes, core1TailBytes :: Int
core1SettledAddress = 0x40a5b040
core1RecordBytes = 0x80
core1TailBytes = 0x30 + 0x24

word32 :: B.ByteString -> Int -> Word32
word32 bytes offset = sum [fromIntegral (B.index bytes (offset + i)) * 256 ^ i | i <- [0 .. 3]]

data ReadSpan = ReadSpan { fileOffset :: Word32, buffer :: Word32, returnedBytes :: Word32, identity :: (Word32, Word32) }

data Decode = Decode { source :: Word32, sourceBytes :: Word32, produced :: Word32, covered :: Bool, dimensions :: Word32 }

ensure :: Bool -> String -> Either String ()
ensure ok refusal = if ok then Right () else Left refusal

readFileGenerations :: Word32 -> B.ByteString -> Either String (ReadSpan, ReadSpan)
readFileGenerations build snapshot = do
  let w = word32 snapshot
      readSpan offset = do
        let field i = w (offset + i*4)
            end = toInteger (field 5) + toInteger (field 7)
        ensure (field 0 == 4 && field 1 /= 0 && field 6 > 0 && field 6 == field 7 && end <= 0x20000000)
          "PLAY file generation did not close after a full read into guest RAM"
        pure (ReadSpan (field 4) (field 5) (field 7) (field 2, field 3))
  ensure (w 0 == 0x31464d58 && w 4 == build && w 8 == 2 && w 12 == 0 && w 24 == 0)
    "PLAY file receipt has the wrong build, active generation or refusal"
  first <- readSpan 32
  second <- readSpan 64
  ensure (identity first == identity second && fileOffset first == 0 && fileOffset second == returnedBytes first
    && toInteger (buffer first) + toInteger (returnedBytes first) == toInteger (buffer second))
    "PLAY file generations do not cover adjacent extents of one file"
  pure (first, second)

fileFields :: Word32 -> ReadSpan -> ReadSpan -> [Pair]
fileFields build first second =
  [ "build_id" .= build, "source" .= buffer first
  , "source_bytes" .= (toInteger (returnedBytes first) + toInteger (returnedBytes second))
  , "read_bytes" .= map returnedBytes [first, second], "read_offsets" .= map fileOffset [first, second]
  ]

qualifyPlayFiles :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString -> Either String Value
qualifyPlayFiles build before snapshot after = do
  ensure (B.length snapshot == 96 && before == B.drop 12 snapshot && after == B.drop 8 snapshot)
    "PLAY file receipt is truncated or torn"
  (first, second) <- readFileGenerations build snapshot
  pure (object (fileFields build first second))

qualifyCompactPlay :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString -> Either String Value
qualifyCompactPlay build before snapshot after = do
  let decode offset = do
        let field i = word32 snapshot (offset + i*4)
            base = field 2
            count = field 3
            padding = base .&. 31
            extent start len = len > 0 && toInteger start + toInteger len <= 0x20000000
        ensure (field 0 == 4 && field 1 <= 1 && field 4 == base - padding
          && toInteger (field 5) == toInteger count + toInteger padding && extent (field 4) (field 5)
          && extent (field 6) (field 8) && field 7 .&. 0xffff /= 0 && field 7 `shiftR` 16 /= 0
          && field 9 > 0 && field 9 <= field 8 && field 11 == 0 && field 12 == 0 && field 13 == 0
          && field 14 == build && field 15 `elem` [1,2]) "compact PLAY decode did not return and release normally"
        pure (Decode base count (field 9) (field 1 == 1) (field 7))
  ensure (B.length snapshot == 224 && before == B.take 152 (B.drop 12 snapshot)
    && after == B.take 156 (B.drop 8 snapshot)) "compact PLAY receipt is truncated or torn"
  (first, second) <- readFileGenerations build snapshot
  preview <- decode 96
  full <- decode 160
  ensure (source full == buffer first && toInteger (sourceBytes full) == toInteger (returnedBytes first) + toInteger (returnedBytes second)
    && not (covered preview) && covered full) "compact PLAY full decode is not covered by the two file generations"
  pure (object (fileFields build first second ++
    ["preview_bytes" .= produced preview, "full_bytes" .= produced full,
    "full_width" .= (dimensions full .&. 0xffff), "full_height" .= (dimensions full `shiftR` 16)]))
