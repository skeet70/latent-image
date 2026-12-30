-- | The owned UI's test screen (`//replacement/ui_test_screen`) over an APP1b image, for the emulator only.
module Replacement.RootTask.UiTestScreen (testScreenChanges) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

-- | The linked unit in space the parent leaves free, and branches to it at the frame step and the key event entry.
testScreenChanges :: E.Elf -> B.ByteString -> Either String [Change]
testScreenChanges elf parent = do
  frame <- address "xm1_ui_frame_entry"
  key <- address "xm1_ui_key_entry"
  parentStep <- address "xm1_ui_parent_frame_step"
  parentFrame <- maybe (Left "the parent's frame step is not owned") Right (branchTarget frameStep (wordAt parent frameStep))
  unless (wordAt parent keyEvent == keyEventWord) (Left "the parent's key event entry is not stock's")
  forM_ sections $ \s -> forM_ (addresses s) $ \at -> unless (wordAt parent at `elem` free s) (Left ("the parent uses " ++ hex at))
  frameBranch <- jump frameStep frame
  keyBranch <- jump keyEvent key
  pure ([ Change at (wordAt parent at) word
        | s <- sections, E.sectionType s == progbits, at <- addresses s
        , let word = if at == parentStep then parentFrame else wordAt (E.elfBytes elf) (E.sectionOffset s + at - E.sectionAddress s)
        , word /= wordAt parent at ]
    ++ [Change frameStep (wordAt parent frameStep) frameBranch, Change keyEvent keyEventWord keyBranch])
  where
    frameStep = 0x6d7920
    keyEvent = 0x6a1c50
    keyEventWord = 0xe92d4830 -- push {r4, r5, r11, lr}
    progbits = 1
    sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
    addresses s = [E.sectionAddress s, E.sectionAddress s + 4 .. E.sectionAddress s + E.sectionSize s - 4]
    -- State the image does not load has to be zero in the parent.
    free s = if E.sectionType s == progbits then [0, trapFill, propertyTrap] else [0]
    propertyTrap = 0xe7f000f0
    address name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
      [at] -> Right at
      _ -> Left ("the link does not define one " ++ name)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
