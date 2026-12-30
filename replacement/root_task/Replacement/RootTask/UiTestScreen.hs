-- | The owned UI's units that are placed in free space of an image: the emulator's test screen
-- (`//replacement/ui_test_screen`) and the drawing measurement (`//replacement/ui_measure`).
module Replacement.RootTask.UiTestScreen (testScreenChanges, StripUse (..), measureChanges) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, call, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

-- | The linked unit in space the parent leaves free, branches to it at the frame step and the key event entry, and its
-- receive in the interface task's loop.
testScreenChanges :: E.Elf -> B.ByteString -> Either String [Change]
testScreenChanges elf parent = do
  frame <- symbolAddress elf "xm1_ui_frame_entry"
  key <- symbolAddress elf "xm1_ui_key_entry"
  receive <- symbolAddress elf "xm1_ui_receive"
  parentStep <- symbolAddress elf "xm1_ui_parent_frame_step"
  parentFrame <- maybe (Left "the parent's frame step is not owned") Right (branchTarget frameStep (wordAt parent frameStep))
  unless (wordAt parent keyEvent == keyEventWord) (Left "the parent's key event entry is not stock's")
  unless (wordAt parent interfaceReceive == receiveWord) (Left "the parent's interface task does not call stock's receive")
  placed <- unitWords (\at -> if at == parentStep then Just parentFrame else Nothing) elf parent
  frameBranch <- jump frameStep frame
  keyBranch <- jump keyEvent key
  receiveCall <- call interfaceReceive receive
  pure (placed ++ [ Change frameStep (wordAt parent frameStep) frameBranch, Change keyEvent keyEventWord keyBranch
                  , Change interfaceReceive receiveWord receiveCall ])
  where
    frameStep = 0x6d7920
    keyEvent = 0x6a1c50
    keyEventWord = 0xe92d4830 -- push {r4, r5, r11, lr}
    interfaceReceive = 0x11090bc
    receiveWord = 0xebd87095 -- bl 0x725318

-- | Whether the measurement finds its strip clear. `StripInUse` is the control for its refusal.
data StripUse = StripClear | StripInUse deriving (Eq, Show)

-- | The linked measurement in space the parent leaves free, and its start in place of a call the start then makes.
measureChanges :: StripUse -> E.Elf -> B.ByteString -> Either String [Change]
measureChanges use elf parent = do
  start <- symbolAddress elf "xm1_ui_measure_start"
  strip <- symbolAddress elf "xm1_ui_measure_strip"
  unless (wordAt parent afterTasks == stockCall) (Left "the parent's task constructor does not make stock's call at 0xef8d4c")
  placed <- unitWords (const Nothing) elf parent
  startCall <- call afterTasks start
  pure (placed ++ [Change (strip + 0x800) 0 0x55534544 | use == StripInUse] ++ [Change afterTasks stockCall startCall])
  where
    afterTasks = 0xef8d4c
    stockCall = 0xeb014d85 -- bl 0xf4c368

-- | The words of a unit's link that differ from the parent, which has to leave all of its space free.
unitWords :: (Word32 -> Maybe Word32) -> E.Elf -> B.ByteString -> Either String [Change]
unitWords substitute elf parent = do
  forM_ sections $ \s -> forM_ (addresses s) $ \at -> unless (wordAt parent at `elem` free s) (Left ("the parent uses " ++ hex at))
  pure [ Change at (wordAt parent at) word
       | s <- sections, E.sectionType s == progbits, at <- addresses s
       , let word = fromMaybe (wordAt (E.elfBytes elf) (E.sectionOffset s + at - E.sectionAddress s)) (substitute at)
       , word /= wordAt parent at ]
  where
    progbits = 1
    sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
    addresses s = [E.sectionAddress s, E.sectionAddress s + 4 .. E.sectionAddress s + E.sectionSize s - 4]
    -- State the image does not load has to be zero in the parent.
    free s = if E.sectionType s == progbits then [0, trapFill, propertyTrap] else [0]
    propertyTrap = 0xe7f000f0

symbolAddress :: E.Elf -> String -> Either String Word32
symbolAddress elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
  [at] -> Right at
  _ -> Left ("the link does not define one " ++ name)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
