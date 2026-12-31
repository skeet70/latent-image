-- | KD4c: the owned interrupt vectors of both loaders (`vectors-a.ld`, `vectors-b.ld`), which each core's slots reach once
-- the journal's writer has taken `xm1_trace_wire::vector_progress`'s steps, and the wait they call (`vector-wait.ld`).
module Replacement.RootTask.Vectors (Links (..), vectorChanges, startedChanges, peerStartedChanges, Control (..), controls, controlChange) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.List (partition, sort, sortOn)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.DomainB (Linked (..), filler)
import Replacement.RootTask.NandGuards (Change (..), wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

data Links = Links {vectorsA, vectorsB, calledWait :: Linked}

-- | The trap fill each loader's link takes.
fillRunsA, fillRunsB :: [(Word32, Word32)]
fillRunsA = [(0x45830, 0x45b40), (0x48b34, 0x48e38)]
fillRunsB = [(0xd57f0, 0xd5b00), (0xd8af4, 0xd8df8)]

-- | The words of the bounded waits' bank and of core 1's bank the called waits change, as `witness-spin.ld` and
-- `witness-core1.ld` link them, and the free bytes behind each with what they hold.
waitWords :: [(Word32, Word32)]
waitWords = [(0xb2809c, 0xe7e63c53), (0xb280b4, 0xe7e62c53), (0xb280f0, 0xead4606a), (0xb2827c, 0xe3870a01)]
  ++ [(0xb2a128, 0xe7e62c53), (0xb2a164, 0xead6984d), (0xb2b418, 0xe213147f)]

waitSpaces :: [((Word32, Word32), Word32)]
waitSpaces = [((0xb285b8, 0xb28600), 0), ((0xb2bbd8, 0xb2bc00), filler)]

-- | `vector_progress`'s words, the first of them the step, and its `SECONDARY_ARMED`.
stepWords :: [Word32]
stepWords = [0xb206d4, 0xb206d8 .. 0xb206e0]

armed :: Word32
armed = 1

-- | The first words of the pages KD4b and KD4a count in.
interruptPages :: [Word32]
interruptPages = [0xb20f00, 0xb24f00]

interruptMagic :: Word32
interruptMagic = 0x31424349

-- | Refused: an image without owned interrupt control in both loaders; a run outside its places or over a word that is not
-- what it replaces; a progress word that is not zero.
vectorChanges :: Links -> B.ByteString -> Either String [Change]
vectorChanges links boot = do
  forM_ interruptPages $ \page -> check (wordAt boot page == interruptMagic) ("the image has no interrupt control that counts at " ++ hex page)
  forM_ [(vectorsA links, fillRunsA), (vectorsB links, fillRunsB)] $ \(link, places) -> do
    check (map fst (linkedRuns link) `sameSet` map fst places) "a vector link's runs do not start at their places"
    forM_ (linkedRuns link) $ \(at, bytes) -> do
      check (any (inside (at, bytes)) places) ("the run at " ++ hex at ++ " leaves its place")
      forM_ (wordsOf (at, bytes)) $ \(word, _) -> check (wordAt boot word == trapFill) (hex word ++ " is not trap fill")
  let (changed, added) = splitRuns (linkedRuns (calledWait links))
  check (map fst changed `sameSet` map fst waitWords && all ((== 4) . B.length . snd) changed) "the called wait changes other words of the waits' bank"
  check (map fst added `sameSet` map (fst . fst) waitSpaces && all (\run -> any (inside run . fst) waitSpaces) added) "a called wait leaves its space"
  forM_ waitWords $ \(at, old) -> check (wordAt boot at == old) (hex at ++ " is not the waits' word")
  forM_ [(at, free) | ((low, high), free) <- waitSpaces, at <- [low, low + 4 .. high - 4]] $ \(at, free) -> check (wordAt boot at == free) (hex at ++ " behind the waits is not free")
  forM_ stepWords $ \at -> check (wordAt boot at == 0) (hex at ++ " in the vectors' progress words is not zero")
  let new = (minimum stepWords, armed) : concatMap wordsOf (concatMap linkedRuns [vectorsA links, vectorsB links, calledWait links])
  pure [Change at (wordAt boot at) word | (at, word) <- sortOn fst new, wordAt boot at /= word]
  where
    check ok message = unless ok (Left message)
    hex at = "0x" ++ showHex at ""
    sameSet left right = sort left == sort right
    inside (at, bytes) (low, high) = B.length bytes `mod` 4 == 0 && low <= at && at + fromIntegral (B.length bytes) <= high
    wordsOf (at, bytes) = [(at + offset, wordAt bytes offset) | offset <- [0, 4 .. fromIntegral (B.length bytes) - 4]]
    splitRuns = partition ((`notElem` map (fst . fst) waitSpaces) . fst)

-- | What an image with KD4c does wrong on purpose.
data Control
  = ExitKeepsStaleBits -- ^ Core 0's exit writes the flags and the control byte of SPSR alone, so the IT bits are the last ones there.
  | PrimaryExitHang -- ^ Core 0 stops in its first outermost owned exit, in place of the global lock's release.
  | SecondaryExitHang -- ^ The same on core 1.
  deriving (Eq, Show)

controls :: [(String, Control)]
controls = [("exit-stale-it", ExitKeepsStaleBits), ("core0-exit-hang", PrimaryExitHang), ("core1-exit-hang", SecondaryExitHang)]

controlChange :: Control -> B.ByteString -> Either String [Change]
controlChange control boot = do
  let (at, before, after) = case control of
        ExitKeepsStaleBits -> (0x458e4, 0xe16ff001, 0xe169f001) -- msr SPSR_fsxc, r1; msr SPSR_fc, r1
        PrimaryExitHang -> (0x48c90, 0xebffe6d9, here) -- bl 0x427fc; b .
        SecondaryExitHang -> (0xd8bfc, 0xebffe6fe, here) -- bl 0xd27fc; b .
      here = 0xeafffffe
  unless (wordAt boot at == before) (Left ("0x" ++ showHex at " does not hold KD4c's word"))
  pure [Change at before after]

-- | KD5b: both loaders' entries without the switch and its step, which the image starts at: every slot holds an owned entry.
-- Refused: an image that does not hold KD5a's entries.
peerStartedChanges :: (Linked, Linked) -> (Linked, Linked) -> B.ByteString -> Either String [Change]
peerStartedChanges (oldA, oldB) (newA, newB) boot = do
  let step = minimum stepWords
  unless (wordAt boot step == armed) (Left "the image does not start at the switch's first step")
  (Change step armed switched :) <$> ((<>) <$> startedChanges oldA newA boot <*> startedChanges oldB newB boot)
  where switched = 3

-- | KD5a: loader A's entries without the switch, for an image whose reset entry writes the slots. Refused: an image that
-- does not hold the link @old@.
startedChanges :: Linked -> Linked -> B.ByteString -> Either String [Change]
startedChanges old new boot = do
  forM_ [(at, word) | run <- linkedRuns old, (at, word) <- wordsOf run] $ \(at, word) ->
    unless (wordAt boot at == word) (Left ("0x" ++ showHex at " is not the vector link's word"))
  forM_ (linkedRuns new) $ \(at, bytes) ->
    unless (any (\(low, high) -> low <= at && at + fromIntegral (B.length bytes) <= high) (fillRunsA <> fillRunsB)) (Left ("the run at 0x" ++ showHex at " leaves its place"))
  let owned = concatMap wordsOf (linkedRuns new)
      freed = [(at, trapFill) | run <- linkedRuns old, (at, _) <- wordsOf run, at `notElem` map fst owned]
  pure [Change at (wordAt boot at) word | (at, word) <- sortOn fst (owned ++ freed), wordAt boot at /= word]
  where wordsOf (at, bytes) = [(at + offset, wordAt bytes offset) | offset <- [0, 4 .. fromIntegral (B.length bytes) - 4]]
