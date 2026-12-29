-- | Turns stock's held one-word loops into owned panics: each loop branches to its own two words in loader A's retired
-- fill, which load its line and branch to its unit's `mov r0, #unit`, `svc #0x57544e`, `b .`. The code runs on either
-- core: core 0's panic reaches W2, core 1's its domain's record and `0xd0cf4`.
module Replacement.RootTask.HeldLoops (heldLoopChanges, publishedTable) where

import Control.Monad (forM, forM_, unless)
import Data.Bits (shiftR, (.|.))
import qualified Data.ByteString as B
import Data.List (sortOn)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)
import Replacement.RootTask.WitnessPlacement (checkWitnessPatches, trapFill)
import Replacement.Witness.HeldLoops

-- | In K2's retired run "blocks", after core 1's armed-step gate `[0x4b500, 0x4b518)`.
loopCode :: Word32
loopCode = 0x4b518

selfBranch :: Word32
selfBranch = 0xeafffffe

-- | The changes to an FFBOOT and the retired spans they occupy. Refused: a site that is not `b .`, and whatever
-- `checkWitnessPatches` refuses.
heldLoopChanges :: B.ByteString -> Either String ([(Word32, Word32)], [Change])
heldLoopChanges boot = do
  longEnough boot
  (sites, code) <- heldLoopWords
  forM_ sites $ \(loop, _) -> unless (wordAt boot loop == selfBranch) (Left ("0x" ++ showHex loop " is not a one-word loop"))
  occupied <- checkWitnessPatches boot ((loopCode, bytes (map snd code)) : [(loop, bytes [enter]) | (loop, enter) <- sites])
  pure (occupied, sortOn changeAddress ([Change loop selfBranch enter | (loop, enter) <- sites] ++ [Change at trapFill word | (at, word) <- code]))
  where
    bytes = B.concat . map (\word -> B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]])

-- | The table an image's panics are numbered from: `heldLoopTable`, or `Nothing` where stock's loops all stand. Refused:
-- an image with any other words at the loops or in their code.
publishedTable :: B.ByteString -> Either String (Maybe Word32)
publishedTable boot = do
  longEnough boot
  (sites, code) <- heldLoopWords
  if all holds (sites ++ code) then Right (Just heldLoopTable)
    else if all (\(loop, _) -> wordAt boot loop == selfBranch) sites then Right Nothing
      else Left "the image's held loops are not numbered from this tool's table"
  where holds (at, word) = wordAt boot at == word

longEnough :: B.ByteString -> Either String ()
longEnough boot = unless (B.length boot >= 0x1040000) (Left "the image is shorter than its held loops")

-- | Each loop with its branch, and the panics' code, by address.
heldLoopWords :: Either String ([(Word32, Word32)], [(Word32, Word32)])
heldLoopWords = do
  (sites, heads) <- unzip <$> forM (zip [loopCode, loopCode + 8 ..] loops) (\(entry, (context, number, loop)) -> do
    enter <- jump loop entry
    leave <- jump (entry + 4) (tailOf context)
    pure ((loop, enter), [0xe3a01000 .|. number, leave]))
  let tails = [[0xe3a00000 .|. loopUnit context, 0xef57544e, selfBranch] | context <- contexts]
  pure (sites, zip [loopCode, loopCode + 4 ..] (concat (heads ++ tails)))
  where
    contexts = [minBound .. maxBound]
    loops = [(context, number, loop) | context <- contexts, (number, loop) <- zip [1 ..] (heldLoops context)]
    tailOf context = loopCode + 8 * fromIntegral (length loops) + 12 * fromIntegral (fromEnum context)
