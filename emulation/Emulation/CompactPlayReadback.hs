{-# LANGUAGE OverloadedStrings #-}
module Emulation.CompactPlayReadback (readCompactPlay, qualifyCompactPlay) where

import Data.Aeson (Value, encode, object, (.=))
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
import System.FilePath ((</>))

readCompactPlay :: Bridge -> FilePath -> ReceiptPlacement -> ColdPlayReceipt -> IO Value
readCompactPlay bridge directory file play = do
  let base = receiptBase file
      bytes = fromIntegral (receiptLength file) + coldPlayReceiptBytes play
      alias = fromIntegral base + 0x40000000
      headerAddress = 0x40aca400
      windows = [ RouteWindow 0 headerAddress 32 "fixed boot header"
                , RouteWindow 1 (alias + 12) 152 "PLAY terminal generations before snapshot"
                , RouteWindow 2 alias bytes "owned file and PLAY receipts"
                , RouteWindow 3 (alias + 8) 156 "PLAY terminal generations after snapshot" ]
      hex address = let digits = showHex address "" in "0x" ++ replicate (8-length digits) '0' ++ digits
  require (receiptLength file == 96 && coldPlayReceiptBytes play == 128
    && base + receiptLength file == coldPlayReceiptStart play) "compact PLAY receipt extents are not adjacent"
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
    [header, before, snapshot, after] -> do
      require (requests == length windows && header == boot && snapshot == stopped) "compact USB receipt differs from the stopped image"
      result <- either harness pure (qualifyCompactPlay (word32 boot 16) before snapshot after)
      pure (object ["requests" .= requests, "bytes" .= sum (map routeWindowBytes windows), "receipt" .= result])
    _ -> harness "compact PLAY read returned an unexpected window set"

word32 :: B.ByteString -> Int -> Word32
word32 bytes offset = sum [fromIntegral (B.index bytes (offset + i)) * 256 ^ i | i <- [0 .. 3]]

data ReadSpan = ReadSpan { fileOffset :: Word32, buffer :: Word32, returnedBytes :: Word32, identity :: (Word32, Word32) }

data Decode = Decode { source :: Word32, sourceBytes :: Word32, produced :: Word32, covered :: Bool, dimensions :: Word32 }

qualifyCompactPlay :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString -> Either String Value
qualifyCompactPlay build before snapshot after = do
  let ensure ok refusal = if ok then Right () else Left refusal
      w = word32 snapshot
      readSpan offset = do
        let field i = w (offset + i*4)
        ensure (field 0 == 4 && field 1 /= 0 && field 6 > 0 && field 6 == field 7)
          "compact PLAY file generation did not close after its full read"
        pure (ReadSpan (field 4) (field 5) (field 7) (field 2, field 3))
      decode offset = do
        let field i = w (offset + i*4)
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
  ensure (w 0 == 0x31464d58 && w 4 == build && w 8 == 2 && w 12 == 0 && w 24 == 0)
    "compact PLAY file receipt has the wrong build, active generation or refusal"
  first <- readSpan 32
  second <- readSpan 64
  preview <- decode 96
  full <- decode 160
  ensure (identity first == identity second && fileOffset first == 0 && fileOffset second == returnedBytes first
    && toInteger (buffer first) + toInteger (returnedBytes first) == toInteger (buffer second)
    && source full == buffer first && toInteger (sourceBytes full) == toInteger (returnedBytes first) + toInteger (returnedBytes second)
    && not (covered preview) && covered full) "compact PLAY full decode is not covered by the two file generations"
  pure (object ["build_id" .= build, "source" .= source full, "source_bytes" .= sourceBytes full,
    "read_bytes" .= map returnedBytes [first,second], "read_offsets" .= map fileOffset [first,second],
    "preview_bytes" .= produced preview, "full_bytes" .= produced full,
    "full_width" .= (dimensions full .&. 0xffff), "full_height" .= (dimensions full `shiftR` 16)])
