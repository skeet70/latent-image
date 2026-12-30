-- | KD4b: loader A's owned interrupt control (`icb-a.ld`) over an image that holds KD4a.
module Replacement.RootTask.PrimaryInterrupts (primaryInterruptChanges) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.List (sort, sortOn)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.DomainB (Changes (..), Linked (..), Unit (InterruptControl))
import Replacement.RootTask.NandGuards (Change (..), wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

loaderA :: (Word32, Word32)
loaderA = (0x40000, 0x4dae0)

-- | The parts of the K7 fill in loader A that `icb-a.ld` takes.
fillRuns :: [(Word32, Word32)]
fillRuns = [(0x454f4, 0x4582c), (0x4971c, 0x499f4)]

-- | `xm1_trace_wire::interrupt_progress`: its page with loader A's block, its first word, and the page KD4a writes that word to.
page, pageEnd, pageMagic, secondaryPage :: Word32
page = 0xb20f00
pageEnd = 0xb20fc0
pageMagic = 0x31424349
secondaryPage = 0xb24f00

-- | The changes to @boot@, over the pinned @stock@ loader A. Refused: an image without KD4a; a run outside loader A; a word
-- under a run that is neither stock's nor, in `fillRuns`, trap fill; a used page.
primaryInterruptChanges :: B.ByteString -> B.ByteString -> Linked -> Either String Changes
primaryInterruptChanges stock boot link = do
  check (B.length stock == fromIntegral (snd loaderA - fst loaderA)) "loader A's stock bytes have another length"
  check (wordAt boot secondaryPage == pageMagic) "the image does not hold KD4a"
  let runs = sort [(at, at + fromIntegral (B.length bytes)) | (at, bytes) <- linkedRuns link]
      inside (low, high) (low', high') = low' <= low && high <= high'
  check (and (zipWith (\(_, high) (low, _) -> high <= low) runs (drop 1 runs))) "two runs overlap"
  forM_ (linkedRuns link) $ \(at, bytes) -> do
    let span' = (at, at + fromIntegral (B.length bytes))
        before word = if any (inside span') fillRuns then trapFill else wordAt stock (word - fst loaderA)
    check (B.length bytes `mod` 4 == 0 && at `mod` 4 == 0 && inside span' loaderA) ("the run at " ++ hex at ++ " leaves its places")
    forM_ [at, at + 4 .. snd span' - 4] $ \word -> check (wordAt boot word == before word) (hex word ++ " does not hold what the run replaces")
  forM_ [page, page + 4 .. pageEnd - 4] $ \word -> check (wordAt boot word == 0) (hex word ++ " in the counter page is not zero")
  let new = (page, pageMagic) : [(at + offset, wordAt bytes offset) | (at, bytes) <- linkedRuns link, offset <- [0, 4 .. fromIntegral (B.length bytes) - 4]]
  pure Changes
    { changesMade = [Change at (wordAt boot at) word | (at, word) <- sortOn fst new, wordAt boot at /= word]
    , bodies = []
    , replacedRuns = [(InterruptControl, run) | run <- runs] }
  where
    check ok message = unless ok (Left message)
    hex at = "0x" ++ showHex at ""
