-- | Turns stock's held one-word loops into owned panics: each loop branches to its own two words in loader A's retired
-- fill, which load its line and branch to its unit's `mov r0, #unit`, `svc #0x57544e`, `b .`. The code runs on either
-- core: core 0's panic reaches W2, core 1's its domain's record and `0xd0cf4`.
module Replacement.RootTask.HeldLoops (heldLoopChanges) where

import Control.Monad (forM, unless)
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
  unless (B.length boot >= 0x1040000) (Left "the image is shorter than its held loops")
  (sites, heads) <- unzip <$> forM (zip [loopCode, loopCode + 8 ..] loops) (\(entry, (context, number, loop)) -> do
    unless (wordAt boot loop == selfBranch) (Left ("0x" ++ showHex loop " is not a one-word loop"))
    enter <- jump loop entry
    leave <- jump (entry + 4) (tailOf context)
    pure (Change loop selfBranch enter, [0xe3a01000 .|. number, leave]))
  let tails = [[0xe3a00000 .|. loopUnit context, 0xef57544e, selfBranch] | context <- contexts]
      code = concat (heads ++ tails)
  occupied <- checkWitnessPatches boot ((loopCode, bytes code) : [(changeAddress site, bytes [changeNew site]) | site <- sites])
  pure (occupied, sortOn changeAddress (sites ++ [Change at trapFill word | (at, word) <- zip [loopCode, loopCode + 4 ..] code]))
  where
    contexts = [minBound .. maxBound]
    loops = [(context, number, loop) | context <- contexts, (number, loop) <- zip [1 ..] (heldLoops context)]
    tailOf context = loopCode + 8 * fromIntegral (length loops) + 12 * fromIntegral (fromEnum context)
    bytes = B.concat . map (\word -> B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]])
