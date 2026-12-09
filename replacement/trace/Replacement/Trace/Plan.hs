{-# LANGUAGE OverloadedStrings #-}
-- | The C1 read plan, also the freeze plan: one `read-ram` window list from an image's `llvm-nm`
-- symbols (the fixed-image stager's input), ordered by value because a body read can stop partway.
module Replacement.Trace.Plan
  ( Role (..), Window (..), LogStore (..)
  , maxWindowBytes, maxRequests, flagAddress, heapBreakAddress, bootLogAddress, bootLogBytes
  , logStoreAddress, logStoreHeaderBytes, logStoreBytes, tickAddress, haltSymbols
  , planWindows, renderPlan, parsePlan
  ) where

import Control.Monad (forM, unless, when)
import Data.Aeson (Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Char (isHexDigit)
import Data.Word (Word32)
import qualified FujiAF.FirstStage as F
import Numeric (readHex, showHex)
import Replacement.Trace.Layout

-- | `read-ram`'s limits (transport/README.md `read-ram`; FujiAF.ReadRam `readRamRequestLength`
-- and `readRamRequestCap`): one request per window of at most 248 bytes, 2,032 requests a run.
maxWindowBytes, maxRequests :: Int
maxWindowBytes = 248
maxRequests = 2032

flagAddress, heapBreakAddress, bootLogAddress, logStoreAddress, tickAddress :: Word32
flagAddress = 0x0061c008
heapBreakAddress = 0x00829a08
bootLogAddress = 0x400a0040
logStoreAddress = 0x400a0800
tickAddress = 0x400c0800

bootLogBytes, logStoreHeaderBytes, logStoreBytes :: Int
bootLogBytes = 0xa0
logStoreHeaderBytes = 0x34
logStoreBytes = 0x1fff4

data Role
  = Flag | TraceHead | BankRecord | HaltRecord String | HeapBreak | Counters Int | KeepFirst Int
  | Wrapping Int | StatusAgain | BootLog | LogHeader | Tick | LogSlots
  deriving (Eq, Show)

data Window = Window
  { windowIndex :: Int, windowAddress :: Word32, windowBytes :: Int, windowPurpose :: String, windowRole :: Role }
  deriving (Eq, Show)

-- | The whole stock log store, or only its header and tick cell.
data LogStore = LogStoreFull | LogStoreHeader deriving (Eq, Show)

-- | The bank's existing halt and frame records and their evidence.
haltSymbols :: [(String, String)]
haltSymbols =
  [ ("rb_unit_halt_record", "RBHL magic, entry, class, argument, return (replacement/menu_engine/adapter/entry.S)")
  , ("rb_heap_halt_record", "RBHP magic, break, increment (replacement/saclac/src/heap_break.rs)")
  , ("XM1_SACLAC_SELECTION_HALT", "halted flag and unknown sender (replacement/saclac/root/src/selection_halt.rs)")
  , ("rb_render_frame_record", "RBFR frame record, layout 1 (replacement/render_adapter/README.md)") ]

data Region = Region Role Word32 Int String

regions :: LogStore -> [F.Symbol] -> Either String [Region]
regions store symbols = do
  trace <- F.lookupSymbol symbols "XM1_TRACE"
  unless (F.symbolSize trace == fromIntegral traceBytes)
    (Left ("XM1_TRACE is " ++ show (F.symbolSize trace) ++ " bytes, not schema 1's " ++ show traceBytes))
  body <- F.symbolAddress <$> F.lookupSymbol symbols "__fixed_body_start"
  halts <- forM haltSymbols $ \(name, evidence) -> do
    symbol <- F.lookupSymbol symbols name
    when (F.symbolSize symbol == 0) (Left (name ++ " has no size"))
    pure (Region (HaltRecord name) (F.symbolAddress symbol) (fromIntegral (F.symbolSize symbol)) (name ++ ": " ++ evidence))
  let alias = uncachedAlias (F.symbolAddress trace)
      at offset = alias + fromIntegral offset
      perCore role offset bytes what = [Region (role core) (at (offset core)) bytes ("XM1_TRACE core " ++ show core ++ " " ++ what ++ viaAlias) | core <- [0 .. coreCount - 1]]
      viaAlias = " through the bit-30 uncached alias (E-XM1-MPU-BOOT-RECORD-150; replacement/trace/src/lib.rs)"
  pure $
    [ Region Flag flagAddress 4 "0x61c008 preloaded flag: 1 = SD RAM image running, 0 = NAND boot; read by 0x657184 (bytes, reports/replacement-inventory-baseline.md), set by recovery/SdRamImage.hs"
    , Region TraceHead alias headBytes ("XM1_TRACE header, per-core status and panic records, schema 1" ++ viaAlias)
    , Region BankRecord (body - 32) 32 "fixed record header at __fixed_body_start - 32: magic, load address, size, CRC, build id, BSS bounds (replacement/fixed_image/Replacement/FixedImage/Record.hs)" ]
    ++ halts
    ++ [Region HeapBreak heapBreakAddress 4 "general heap break word of runtime_extend_heap_break 0x72b110 (replacement/saclac/src/heap_break.rs; emulation/README.md heap log)"]
    ++ perCore Counters counterOffset (counterCapacity * 4) "counter table: kernel entries of A and B, then owned counters"
    ++ perCore KeepFirst keepOffset (keepCapacity * recordBytes) "keep-first ring"
    ++ perCore Wrapping wrapOffset (wrapCapacity * recordBytes) "wrapping ring"
    ++ [ Region StatusAgain (at statusOffset) (coreCount * statusStride) ("XM1_TRACE per-core status again, after the rings, to bound wrapping writes made during the read" ++ viaAlias)
       , Region BootLog bootLogAddress bootLogBytes "boot ROM record-2 logger buffer 0x400a0040 (literal at 0x1fe4, reports/replacement-inventory-baseline.md) and the retained cells to 0x400a00df (reports/full-system-emulation.md)"
       , Region LogHeader logStoreAddress logStoreHeaderBytes "syslog Ver 2.3 store header: capacity +0x1c, next index +0x1e (reports/console-trace-instrument.md, E-LOG-STORE-150)"
       , Region Tick tickAddress 4 "loader tick cell 0x400c0800, the log store's tick (reports/firmware-extraction.md, E-LOG-TICK-SOURCE-150)" ]
    ++ [ Region LogSlots (logStoreAddress + fromIntegral logStoreHeaderBytes) (logStoreBytes - logStoreHeaderBytes) "syslog store slots, 8188 x 16 B to 0x400c07f4 (reports/console-trace-instrument.md, E-LOG-STORE-150)"
       | store == LogStoreFull ]

-- | The plan's windows, at most 248 bytes each; refuses a plan over 2,032 requests.
planWindows :: LogStore -> [F.Symbol] -> Either String [Window]
planWindows store symbols = do
  parts <- regions store symbols
  let chunks = concat [ [ (role, address + fromIntegral offset, min maxWindowBytes (bytes - offset), purpose ++ suffix n count)
                        | (n, offset) <- zip [1 :: Int ..] offsets ]
                      | Region role address bytes purpose <- parts
                      , let offsets = [0, maxWindowBytes .. bytes - 1]
                            count = length offsets ]
      suffix n count = if count == 1 then "" else " [" ++ show n ++ "/" ++ show count ++ "]"
      windows = [Window index address bytes purpose role | (index, (role, address, bytes, purpose)) <- zip [0 ..] chunks]
  unless (length windows <= maxRequests)
    (Left ("plan has " ++ show (length windows) ++ " windows, over read-ram's " ++ show maxRequests ++ " requests"))
  unless (all (\w -> windowBytes w >= 1 && windowBytes w <= maxWindowBytes && length (windowPurpose w) <= 256) windows)
    (Left "a window leaves read-ram's 1..248 bytes or its purpose exceeds 256 characters")
  pure windows

hex8 :: Word32 -> String
hex8 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

renderPlan :: [Window] -> B.ByteString
renderPlan windows = L.toStrict (encode (object ["windows" .= map window windows])) <> "\n"
  where window w = object ["index" .= windowIndex w, "address" .= hex8 (windowAddress w), "length" .= windowBytes w, "purpose" .= windowPurpose w]

-- | A plan document's windows as index, address, length and purpose.
parsePlan :: B.ByteString -> Either String [(Int, Word32, Int, String)]
parsePlan bytes = do
  value <- eitherDecodeStrict' bytes :: Either String Value
  rows <- parseEither (withObject "plan" (.: "windows")) value
  forM rows $ \row -> do
    (index, address, size, purpose) <- parseEither (withObject "window" $ \o -> (,,,) <$> o .: "index" <*> o .: "address" <*> o .: "length" <*> o .: "purpose") row
    case address of
      '0' : 'x' : digits | length digits == 8, all isHexDigit digits, [(a, "")] <- readHex digits -> Right (index, a, size, purpose)
      _ -> Left ("plan window address is not 0xXXXXXXXX: " ++ address)
