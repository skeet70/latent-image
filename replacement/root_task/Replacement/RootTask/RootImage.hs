-- | The words that put the separate Root image (`replacement/saclac/root_image`) in an owned FFBOOT.
module Replacement.RootTask.RootImage
  ( Step (..)
  , ExitForm (..)
  , imageStart
  , exitStub
  , usbWindows
  , rootChanges
  ) where

import Control.Monad (forM, unless)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (sortOn)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)
import Replacement.RootTask.WitnessPlacement (checkWitnessPatches, trapFill)

-- | `Soak` runs the Thumb soak beside stock's Task 43; `Owned` also enters the owned Task 43 and keeps the soak.
data Step = Soak | Owned deriving (Eq, Show)

-- | `StockExit` is the control: the interrupt exit keeps the last resumed task's IT bits.
data ExitForm = RestoringExit | StockExit deriving (Eq, Show)

imageStart :: Word32
imageStart = 0xb36000

-- | In the retired run "blocks", at its end; the held loops fill it from `0x4b518` up.
exitStub :: Word32
exitStub = 0x4bd38

-- | What the USB read adds: the last message Task 43 staged and the image's record.
usbWindows :: [(String, Word32, Word32)]
usbWindows = [("task43_message", 0x4169d374, 12), ("root_record", 0xbf19e0, 0x20)]

-- | The retired spans the step occupies and its word changes, with the linked image's symbols. `0xef8d1c` and `0xef8d48`
-- are in the parent's owned Task 43 constructor. Refused: a site that does not hold the word replaced, and whatever
-- `checkWitnessPatches` refuses.
rootChanges :: Step -> ExitForm -> (String -> Either String Word32) -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
rootChanges step form symbol boot = do
  createTask <- call 0xef8d1c "xm1_root_create_task_bridge"
  soak <- call 0xef8d48 "xm1_root_start_soak"
  resume <- to 0x437a4 "xm1_root_count_resume"
  entries <- case step of
    Soak -> pure []
    Owned -> sequence
      [ to 0xf01bc8 "xm1_saclac_driver_bridge" >>= \word -> pure (Change 0xf01bc8 0xe92d48f0 word)
      , to 0xefcb88 "xm1_saclac_router_entry_bridge" >>= \word -> pure (Change 0xefcb88 0xe92d4800 word)
      , to 0xefca6c "xm1_saclac_dispatch_entry_bridge" >>= \word -> pure (Change 0xefca6c 0xe92d4ff0 word) ]
  counted <- to (exitStub + 16) "xm1_root_count_return"
  back <- jump (exitStub + 12) 0x40364
  enter <- jump 0x40360 exitStub
  let -- bic r1, r1, #0x100 (A); msr SPSR_fsxc, r1; tst r1, #0xfc00; beq 0x40364; b count
      code = [0xe3c11c01, 0xe16ff001, 0xe3110b3f, (back .&. 0x0fffffff), counted]
      stub = [Change at trapFill word | (at, word) <- zip [exitStub, exitStub + 4 ..] code]
      exit = case form of
        RestoringExit -> Change 0x40360 0xe169f001 enter : stub
        StockExit -> []
      sites = [Change 0xef8d1c 0xebe0b42d createTask, Change 0xef8d48 0xeb03c5ae soak, Change 0x437a4 0xe8bd0ff0 resume] ++ entries
      changes = sortOn changeAddress (exit ++ sites)
  _ <- forM changes $ \change ->
    unless (wordAt boot (changeAddress change) == changeOld change)
      (Left ("0x" ++ showHex (changeAddress change) " does not hold the word the step replaces"))
  occupied <- case form of
    RestoringExit -> checkWitnessPatches boot [(exitStub, bytes code)]
    StockExit -> pure []
  pure (occupied, changes)
  where
    to at name = symbol name >>= jump at
    call at name = (.|. 0x01000000) <$> to at name
    bytes = B.concat . map (\word -> B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]])
