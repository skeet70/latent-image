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
  , liveSample, poolState, sampleText, changeText, completionLag, lagText, frameRateText, cyclesPerFrameText, rootCyclesNote, commitsPerFrameText, commitsNote, liveSampleJson
  ) where

import Data.Aeson (Value, object, (.=))
import qualified Data.Aeson.Key as K
import Control.Monad (mfilter)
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

-- | One read of the windows; a window the read lacks is `Nothing`. `sampleTick`: when its pool
-- counters were read (the read-ram journal's clock, ns), when the capture has a journal.
-- `sampleRootCycles`: Root's cycle count read next to it, when the plan reads one (the C1 plan);
-- `sampleCommits`: the display interrupts through the owned commit entries, both cores' counts
-- summed (wrapping), likewise. `sampleEmulatedClock`: the capture's transport kept an emulated
-- session clock (an emulator capture), so its host times run slower than the board's.
data LiveSample = LiveSample
  { samplePool :: Maybe [PoolRecord], sampleWindows :: [(String, Maybe B.ByteString)], sampleTick :: Maybe Integer
  , sampleRootCycles, sampleCommits :: Maybe Word32, sampleEmulatedClock :: Bool }

data PoolState = Hold Int | Rotate | Unrecognised
  deriving (Eq, Show)

word32At :: B.ByteString -> Int -> Word32
word32At bytes offset = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + i))) 0 [0 .. 3]

-- | The sample from each window's bytes by name, read at `tick`; no Root cycle or commit count.
liveSample :: Maybe Integer -> (String -> Maybe B.ByteString) -> LiveSample
liveSample tick bytesOf = LiveSample pool [(liveName w, bytesOf (liveName w)) | w <- liveViewWindows] tick Nothing Nothing False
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

-- | The pool counters at blk+0x444c (refills) and blk+0x4450 (output completions).
counters :: LiveSample -> Maybe (Word32, Word32)
counters sample = lookup "reserve" (sampleWindows sample) >>= id >>= \b ->
  if B.length b < 8 then Nothing else Just (word32At b 0, word32At b 4)

-- | Refills less completions.
completionLag :: LiveSample -> Maybe Integer
completionLag sample = (\(refills, completions) -> toInteger refills - toInteger completions) <$> counters sample

-- | The pool's records: a lag past them is more than the frames the pool can hold in flight.
poolRecords :: Integer
poolRecords = 7

-- | The completion lag at `after`, and against `before` its change over the time between them:
-- bounded while it stays within the pool's records or does not rise (completions keep up),
-- growing once it rises past them (completions fall behind, as the emulator shows).
lagText :: Maybe LiveSample -> LiveSample -> String
lagText before after = case completionLag after of
  Nothing -> "completion lag not read"
  Just n -> case before >>= completionLag of
    Nothing -> "completion lag " ++ show n
    Just m ->
      "completion lag " ++ show n ++ " (was " ++ show m ++ ", change " ++ (if n >= m then "+" else "") ++ show (n - m) ++ " over " ++ interval ++ "): "
        ++ if n - m > 0 && n > poolRecords
             then "growing (past the pool's 7 records and rising): completions fall behind the refills (emulator behaviour)"
             else "bounded (within the pool's 7 records or not rising): completions keep up"
  where
    -- Unknown without both reads' journal times, or when the later read's time is not later
    -- (the reads' journals do not share a clock).
    interval = maybe "? s" seconds (mfilter (>= 0) ((-) <$> sampleTick after <*> (before >>= sampleTick)))

-- | `ns` nanoseconds as seconds to the hundredth.
seconds :: Integer -> String
seconds ns = hundredths ((ns + 5000000) `div` 10000000) ++ " s"

-- | `n` hundredths as "U.HH".
hundredths :: Integer -> String
hundredths n = show (n `div` 100) ++ "." ++ replicate (2 - length fraction) '0' ++ fraction where fraction = show (n `mod` 100)

-- | The board's tick rate: 12 MHz.
boardHz :: Integer
boardHz = 12000000

-- | The frame periods the models assume, in board ticks: the FujiMod pin's and upstream's X-M1 body's.
framePeriodModels :: [(Integer, String)]
framePeriodModels =
  [ (400000, "the FujiMod pin's 400,000-tick period (30 fps)")
  , (200000, "upstream's X-M1 body period of 200,000 ticks (60 fps)") ]

-- | The live-view frame rate from `before` to `after`: the refills (blk+0x444c, one per frame
-- refilled; wrapping at 2^32) over the host time between the reads (the read-ram journal's ns),
-- the frame period that implies in 12 MHz board ticks, and which model's period it matches
-- (within 10%). Host time is the board's time only on the body: when either read comes from a
-- transport with an emulated session clock, the line says so and judges no model. Nothing
-- without both reads' counters and a later second read.
frameRateText :: LiveSample -> LiveSample -> Maybe String
frameRateText before after = do
  t0 <- sampleTick before
  t1 <- sampleTick after
  (r0, _) <- counters before
  (r1, _) <- counters after
  let ns = t1 - t0
      frames = toInteger (r1 - r0)
      period = (boardHz * ns + frames * 500000000) `div` (frames * 1000000000)
      matched = [what | frames > 0, (model, what) <- framePeriodModels, 10 * abs (period - model) <= model]
      verdict
        | sampleEmulatedClock before || sampleEmulatedClock after =
            "host time: valid on the body only; this capture's transport kept an emulated session clock and emulation runs slower than real time, so neither model is judged"
        | otherwise = case matched of
            what : _ -> "matches " ++ what ++ ", not " ++ intercalate ", " [other | (_, other) <- framePeriodModels, other /= what]
            [] -> "matches neither " ++ intercalate " nor " (map snd framePeriodModels)
  if ns <= 0 then Nothing else Just
    ( "live-view frame rate: " ++ hundredths ((frames * 100000000000 + ns `div` 2) `div` ns) ++ " fps (\916refills " ++ show frames ++ " over " ++ seconds ns ++ "; "
        ++ (if frames == 0 then "no frame refilled, so no frame period" else "implies a frame period of " ++ show period ++ " board ticks at 12 MHz")
        ++ "): " ++ verdict )

-- | Root's cycles per output frame from `before` to `after`: the change in Root's cycle count over
-- the change in output completions (blk+0x4450); both counters wrap at 2^32. Nothing when either
-- read lacks one of them.
cyclesPerFrameText :: LiveSample -> LiveSample -> Maybe String
cyclesPerFrameText before after = do
  r0 <- sampleRootCycles before
  r1 <- sampleRootCycles after
  (_, d0) <- counters before
  (_, d1) <- counters after
  let cycles = toInteger (r1 - r0)
      frames = toInteger (d1 - d0)
      ratio = if frames == 0 then "no output frame completed" else hundredths ((100 * cycles + frames `div` 2) `div` frames)
  pure ("Root cycles per output frame: " ++ ratio ++ " (" ++ show cycles ++ " cycles over " ++ show frames ++ " completions)")

-- | Where the Root cycle count comes from and the value expected of the ratio.
rootCyclesNote :: String
rootCyclesNote =
  "Root cycle count: the counter XM1_TRACE keeps as task 43's stack-mark scans (no milestone): core 0's driver refreshes the marks once per Root cyclic wake (event 0x4b), and each once-only core-0 milestone (bank entry, Root enable, first idle) adds one; "
    ++ "expected 1.00 cycle per output frame, assuming Root's cycle follows every statistics completion and statistics completes every frame"

-- | Display interrupts per input frame from `before` to `after`: the change in the owned commit
-- entries' count over the change in refills (blk+0x444c); both wrap at 2^32. Nothing when either
-- read lacks one of them.
commitsPerFrameText :: LiveSample -> LiveSample -> Maybe String
commitsPerFrameText before after = do
  c0 <- sampleCommits before
  c1 <- sampleCommits after
  (r0, _) <- counters before
  (r1, _) <- counters after
  let commits = toInteger (c1 - c0)
      frames = toInteger (r1 - r0)
      ratio
        | commits == 0 = "none counted"
        | frames == 0 = "no input frame refilled"
        | otherwise = hundredths ((100 * commits + frames `div` 2) `div` frames)
  pure ("display interrupts per input frame: " ++ ratio ++ " (" ++ show commits ++ " commits over " ++ show frames ++ " refills)")

-- | Where the commit count comes from.
commitsNote :: String
commitsNote =
  "Display interrupt count: owned counter 5 (table index 389) of each core's XM1_TRACE counter table, summed over the cores: one per display interrupt that enters xm1_scanout_commit_zero or _one (both engines); "
    ++ "an image without that counter reads 0 (none counted)"

liveSampleJson :: LiveSample -> Value
liveSampleJson sample = object
  [ "state" .= fmap (\records -> case poolState records of Hold _ -> "HOLD"; Rotate -> "ROTATE"; Unrecognised -> "unrecognised" :: String) (samplePool sample)
  , "displayed_record" .= (fst <$> displayed sample), "displayed_buffer" .= (hex8 . snd <$> displayed sample)
  , "records" .= fmap (map (\r -> object
      [ "buffer" .= hex8 (recordBuffer r), "state" .= ("0x" ++ showHex (recordState r) ""), "width" .= recordWidth r, "height" .= recordHeight r
      , "flags" .= hex8 (recordFlags r), "extra" .= hex8 (recordExtra r) ])) (samplePool sample)
  , "words" .= object
      [ K.fromString name .= fmap (\b -> [hex8 (word32At b o) | o <- [0, 4 .. B.length b - 4]]) bytes | (name, bytes) <- sampleWindows sample, name /= "pool" ]
  , "refills" .= (fst <$> counters sample), "completions" .= (snd <$> counters sample), "completion_lag" .= completionLag sample
  , "tick_ns" .= sampleTick sample, "emulated_session_clock" .= sampleEmulatedClock sample, "root_cycles" .= sampleRootCycles sample, "scanout_commits" .= sampleCommits sample
  , "text" .= sampleText sample ]
