-- | Puts the flash charger (`//replacement/flash:charger`) in an image with the fault path. Its code holds the first limit and
-- the fault path the second. Both are tested in core 0's tick, and core 1 acts when that tick stops, so an image gets the
-- code only with all three.
--
-- A command that uses this module has to refuse a parent whose stock driver `[0x6b4e6c, 0x6b5ca0)` can still run: it sets the
-- same pin without a limit.
module Replacement.RootTask.FlashCharger (codeStart, codeSpace, wordsStart, wordsSpace, chargerChanges) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)
import qualified Replacement.RootTask.SwitchOff as SwitchOff

-- | `flash-charger.ld`.
codeStart, codeSpace, tickEntry, tail' :: Word32
codeStart = 0xb27200
codeSpace = 0x600
tickEntry = codeStart
tail' = codeStart + 0x10

-- | `xm1_trace_wire::charger_progress`, by its cached address. Another unit's words read 0 in the image too, so only that
-- registry shows a clash.
wordsStart, wordsSpace :: Word32
wordsStart = 0xb20c20
wordsSpace = 0x20

-- | The spans taken and the changes, from the fault path's link, the charger's and the parent. The fault path's tick then
-- goes through the charger's to its old target.
chargerChanges :: (SwitchOff.Run -> B.ByteString) -> B.ByteString -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
chargerChanges faultPath linked boot = do
  target <- SwitchOff.installedTickTarget faultPath boot
  let size = B.length linked
  unless (size > 0x14 && size `mod` 4 == 0 && size <= fromIntegral codeSpace) (Left "the charger does not fit")
  unless (wordAt linked (tail' - codeStart) == 0xe7f000f0) (Left "the charger's tail is not where its link puts it")
  clear "code" codeStart codeSpace
  clear "words" wordsStart wordsSpace
  onward <- jump tail' target
  entered <- jump SwitchOff.tickTail tickEntry
  let code = [ Change at 0 (if at == tail' then onward else wordAt linked offset)
             | offset <- [0, 4 .. fromIntegral size - 4], let at = codeStart + offset ]
  pure ([(codeStart, codeStart + codeSpace)], Change SwitchOff.tickTail (wordAt boot SwitchOff.tickTail) entered : code)
  where
    clear name start size = unless (all ((== 0) . wordAt boot) [start, start + 4 .. start + size - 4])
      (Left ("the charger's " ++ name ++ " range at 0x" ++ showHex start " is not clear"))
