{-# LANGUAGE OverloadedStrings #-}
-- | Stock's live-view output pool and the pipeline words it branches on (DisplayPlane; x70view
-- c44204c8c1 tu_0103b1e8.c / tu_01031c54.c, NONMATCHING; offsets checked on RAM): the windows a
-- read plan takes, a sample decoded from them, and the words a read prints. The pipeline block is
-- `pipelineBlock`; the pool is 7 records of 0x18 bytes (+0 buffer address, +4 state, +8 width,
-- +0xc height, +0x10 flags, +0x14 not established). States: 5 displayed, 6 previously displayed,
-- 3/2 output-done candidates, 1 in use, 0x1b unused, 0 free, 0xd rotate-supplied. Holding the
-- displayed frame leaves free or unused records (5, 2/3, 3/2, 1b, 1b, 1b, 1b); rotating through
-- records 0-3 (5/3/2/1) with no free or unused record means output has stalled.
module Replacement.Trace.LiveView
  ( LiveWindow (..), liveViewWindows, pipelineBlock
  , PoolRecord (..), LiveSample (..), PoolState (..)
  , liveSample, poolState, sampleText, changeText, liveSampleJson
  ) where

import Data.Aeson (Value, object, (.=))
import qualified Data.Aeson.Key as K
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import Data.List (intercalate)
import Data.Word (Word32)
import Numeric (showHex)

data LiveWindow = LiveWindow { liveName :: String, liveAddress :: Word32, liveBytes :: Int, livePurpose :: String }

-- | The live-view pipeline block (stock RAM, 0x500c bytes; only the words below are read).
pipelineBlock :: Word32
pipelineBlock = 0x016fec34

-- | The pool and the words, each a small window (not the whole block).
liveViewWindows :: [LiveWindow]
liveViewWindows =
  [ LiveWindow "pool" 0x016fed28 0xa8 "live-view output pool: 7 records x 0x18 (+0 buffer, +4 state: 5 displayed, 6 previous, 3/2 output done, 1 in use, 0x1b unused, 0 free, 0xd rotate; +8 w, +0xc h, +0x10 flags) (DisplayPlane, x70view tu_0103b1e8.c)"
  , word "blk+0x8" 0x8 4 "pipeline block word"
  , word "mode" 0x18 4 "pipeline mode word (picks FUN_0103fd88 or FUN_0102f1b0)"
  , word "reserve" 0x444c 8 "reserve test words +0x444c/+0x4450"
  , word "blk+0x4410" 0x4410 16 "branch words +0x4410..+0x441c"
  , word "blk+0x452c" 0x452c 4 "branch word"
  , word "blk+0x4568" 0x4568 4 "branch word"
  , word "blk+0x4648" 0x4648 4 "branch word"
  , word "blk+0x4eec" 0x4eec 4 "branch word"
  , LiveWindow "request" 0x0169b458 80 "display-path request block 0x0169b458 (80 B, backing at +0x4c) that FUN_00eeb5b4 applies (DisplayPlane)"
  , LiveWindow "shadow" 0x0096bb9c 4 "main-plane shadow word 0x0096bb9c (engine 1, saved 0x96bb60 + 0x3c) (DisplayPlane)" ]
  where
    word name offset bytes what = LiveWindow name (pipelineBlock + offset) bytes
      ("live-view pipeline block 0x016fec34 +0x" ++ showHex offset "" ++ ": " ++ what ++ " (DisplayPlane, x70view tu_0103b1e8.c/tu_01031c54.c)")

data PoolRecord = PoolRecord { recordBuffer, recordState, recordWidth, recordHeight, recordFlags, recordExtra :: Word32 }
  deriving (Eq, Show)

-- | One read of the windows; a window the read lacks is `Nothing`.
data LiveSample = LiveSample { samplePool :: Maybe [PoolRecord], sampleWindows :: [(String, Maybe B.ByteString)] }

data PoolState = Hold Int | Rotate | Unrecognised
  deriving (Eq, Show)

word32At :: B.ByteString -> Int -> Word32
word32At bytes offset = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + i))) 0 [0 .. 3]

-- | The sample from each window's bytes by name.
liveSample :: (String -> Maybe B.ByteString) -> LiveSample
liveSample bytesOf = LiveSample pool [(liveName w, bytesOf (liveName w)) | w <- liveViewWindows]
  where
    pool = bytesOf "pool" >>= \b -> if B.length b < 7 * 0x18 then Nothing else Just
      [ PoolRecord (at 0) (at 4) (at 8) (at 0xc) (at 0x10) (at 0x14) | r <- [0 .. 6], let at o = word32At b (r * 0x18 + o) ]

-- | HOLD: a displayed record and a free or unused one; ROTATE: no free or unused record.
poolState :: [PoolRecord] -> PoolState
poolState records = case ([k | (k, r) <- numbered, recordState r == 5], any spare records) of
  (k : _, True) -> Hold k
  (_, False) -> Rotate
  _ -> Unrecognised
  where
    numbered = zip [0 ..] records
    spare r = recordState r == 0 || recordState r == 0x1b

hex8 :: Word32 -> String
hex8 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

displayed :: LiveSample -> Maybe (Int, Word32)
displayed sample = samplePool sample >>= \records -> case [(k, recordBuffer r) | (k, r) <- zip [0 ..] records, recordState r == 5] of
  d : _ -> Just d
  [] -> Nothing

shadow :: LiveSample -> Maybe Word32
shadow sample = lookup "shadow" (sampleWindows sample) >>= fmap (`word32At` 0) . (>>= \b -> if B.length b < 4 then Nothing else Just b)

-- | The pool's state in words, the displayed buffer and the record states.
sampleText :: LiveSample -> String
sampleText sample = case samplePool sample of
  Nothing -> "pool not read"
  Just records ->
    (case poolState records of
       Hold k -> "pool in HOLD (record " ++ show k ++ " displayed, free/unused record present)"
       Rotate -> "pool in ROTATE (no free record: output stalled)"
       Unrecognised -> "pool in no known pattern (no displayed record)")
      ++ maybe "" (\(_, buffer) -> ", displayed buffer " ++ hex8 buffer) (displayed sample)
      ++ ", states " ++ unwords [showHex (recordState r) "" | r <- records]

-- | Whether the displayed record (and its buffer) or the main-plane shadow changed from `before`
-- to `after`, between `what`.
changeText :: String -> LiveSample -> LiveSample -> String
changeText what before after
  | null changes = "displayed record and main-plane shadow unchanged between " ++ what
  | otherwise = "changed between " ++ what ++ ": " ++ intercalate ", " changes
  where
    shown = maybe "?"
    changes =
      [ "displayed record " ++ shown (\(k, b) -> show k ++ " (" ++ hex8 b ++ ")") d0 ++ " -> " ++ shown (\(k, b) -> show k ++ " (" ++ hex8 b ++ ")") d1
      | let d0 = displayed before; d1 = displayed after, d0 /= d1 ]
      ++ [ "shadow " ++ shown hex8 s0 ++ " -> " ++ shown hex8 s1 | let s0 = shadow before; s1 = shadow after, s0 /= s1 ]

liveSampleJson :: LiveSample -> Value
liveSampleJson sample = object
  [ "state" .= fmap (\records -> case poolState records of Hold _ -> "HOLD"; Rotate -> "ROTATE"; Unrecognised -> "unrecognised" :: String) (samplePool sample)
  , "displayed_record" .= (fst <$> displayed sample), "displayed_buffer" .= (hex8 . snd <$> displayed sample)
  , "records" .= fmap (map (\r -> object
      [ "buffer" .= hex8 (recordBuffer r), "state" .= ("0x" ++ showHex (recordState r) ""), "width" .= recordWidth r, "height" .= recordHeight r
      , "flags" .= hex8 (recordFlags r), "extra" .= hex8 (recordExtra r) ])) (samplePool sample)
  , "words" .= object
      [ K.fromString name .= fmap (\b -> [hex8 (word32At b o) | o <- [0, 4 .. B.length b - 4]]) bytes | (name, bytes) <- sampleWindows sample, name /= "pool" ]
  , "text" .= sampleText sample ]
