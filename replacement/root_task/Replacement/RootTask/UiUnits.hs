{-# LANGUAGE OverloadedStrings #-}

-- | The owned UI's units that are placed in free space of an image: the interface
-- (`//replacement/ui_interface`) and the drawing measurement (`//replacement/ui_measure`).
module Replacement.RootTask.UiUnits (interfaceChanges, StripUse (..), measureChanges) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, call, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

-- | The linked unit over stock's Wi-Fi code, a branch to it at the frame step, and its receives in the loops of the
-- interface task and the owned application task. No emulated route enters the Wi-Fi code; what the unit leaves of its place
-- becomes trap words.
interfaceChanges :: E.Elf -> B.ByteString -> Either String [Change]
interfaceChanges elf parent = do
  frame <- symbolAddress elf "xm1_ui_frame_hook"
  hookStep <- symbolAddress elf "xm1_ui_frame_step"
  receive <- symbolAddress elf "xm1_ui_receive"
  application <- symbolAddress elf "xm1_ui_receive_hook"
  hookReceive <- symbolAddress elf "xm1_ui_application_step"
  parentStep <- symbolAddress elf "xm1_ui_parent_frame_step"
  parentReceiveWord <- symbolAddress elf "xm1_ui_parent_receive"
  parentFrame <- maybe (Left "the parent's frame step is not owned") Right (branchTarget frameStep (wordAt parent frameStep))
  parentReceive <- maybe (Left "the parent's application task is not owned") Right (branchTarget applicationReceive (wordAt parent applicationReceive))
  heldReceive <- maybe (Left "the parent's application task has no receive for held keys") Right (branchTarget applicationHeldReceive (wordAt parent applicationHeldReceive))
  unless (heldReceive == stockApplicationReceive) (Left "the parent's application task does not call stock's receive for held keys")
  unless (wordAt parent interfaceReceive == receiveWord) (Left "the parent's interface task does not call stock's receive")
  unless (wordAt parent saclacDispatch == 0xe92d4ff0 || takesShots) (Left "the parent's Root takes the full press and has no capture")
  let hooks = [frame, frame + 4 .. frame + 12]
  forM_ (unitSections elf) $ \s -> unless (inPlace s || (E.sectionAddress s, E.sectionSize s) == (frame, 16))
    (Left ("the unit leaves its place at " ++ hex (E.sectionAddress s)))
  unless (all ((== 0) . wordAt parent) hooks) (Left ("the parent uses " ++ hex frame))
  let filled = [(parentStep, parentFrame), (hookStep, parentFrame), (hookReceive, parentReceive), (parentReceiveWord, parentReceive)]
      placed = [ Change at (wordAt parent at) word | at <- hooks ++ [placeStart, placeStart + 4 .. placeEnd - 4]
               , let word = fromMaybe (fromMaybe trapFill (unitWord elf at)) (lookup at filled), word /= wordAt parent at ]
  frameBranch <- jump frameStep frame
  receiveCall <- call interfaceReceive receive
  applicationCall <- call applicationReceive application
  heldCall <- call applicationHeldReceive application
  pure (placed ++ [ Change at (wordAt parent at) word
                  | (at, word) <- [(frameStep, frameBranch), (interfaceReceive, receiveCall), (applicationReceive, applicationCall)
                                , (applicationHeldReceive, heldCall)] ])
  where
    inPlace s = E.sectionAddress s >= placeStart && E.sectionAddress s + E.sectionSize s <= placeEnd
    placeStart = 0x12a0000
    placeEnd = 0x12e0000
    frameStep = 0x6d7920
    interfaceReceive = 0x11090bc
    receiveWord = 0xebd87095 -- bl 0x725318
    applicationReceive = 0xc23214
    -- The loop's other receive, while stock holds keys back for the tasks that take the pictures.
    applicationHeldReceive = 0xc22fe0
    stockApplicationReceive = 0xdb5124
    saclacDispatch = 0xefca6c
    -- Root's image names its capture in 16 characters.
    takesShots = any (\text -> not (B.null (snd (B.breakSubstring text parent)))) ["XM1:shot=camera ", "XM1:shot=emulate"]

-- | Whether the measurement finds its strip clear. `StripInUse` is the control for its refusal.
data StripUse = StripClear | StripInUse deriving (Eq, Show)

-- | The linked measurement in space the parent leaves free, and its start in place of a call the start then makes.
measureChanges :: StripUse -> E.Elf -> B.ByteString -> Either String [Change]
measureChanges use elf parent = do
  start <- symbolAddress elf "xm1_ui_measure_start"
  strip <- symbolAddress elf "xm1_ui_measure_strip"
  unless (wordAt parent afterTasks == stockCall) (Left "the parent's task constructor does not make stock's call at 0xef8d4c")
  placed <- unitWords elf parent
  startCall <- call afterTasks start
  pure (placed ++ [Change (strip + 0x800) 0 0x55534544 | use == StripInUse] ++ [Change afterTasks stockCall startCall])
  where
    afterTasks = 0xef8d4c
    stockCall = 0xeb014d85 -- bl 0xf4c368

-- | The words of a unit's link that differ from the parent, which has to leave all of its space free.
unitWords :: E.Elf -> B.ByteString -> Either String [Change]
unitWords elf parent = do
  forM_ sections $ \s -> forM_ (addresses s) $ \at -> unless (wordAt parent at `elem` free s) (Left ("the parent uses " ++ hex at))
  pure [ Change at (wordAt parent at) word
       | s <- sections, loaded s, at <- addresses s, let word = sectionWord elf s at, word /= wordAt parent at ]
  where
    sections = unitSections elf
    addresses s = [E.sectionAddress s, E.sectionAddress s + 4 .. E.sectionAddress s + E.sectionSize s - 4]
    -- State the image does not load has to be zero in the parent.
    free s = if loaded s then [0, trapFill, propertyTrap] else [0]
    propertyTrap = 0xe7f000f0

unitSections :: E.Elf -> [E.Section]
unitSections elf = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]

-- | The unit's word at an address of its link, zero in state.
unitWord :: E.Elf -> Word32 -> Maybe Word32
unitWord elf at = case [s | s <- unitSections elf, E.sectionAddress s <= at, at - E.sectionAddress s < E.sectionSize s] of
  s : _ -> Just (sectionWord elf s at)
  [] -> Nothing

loaded :: E.Section -> Bool
loaded s = E.sectionType s == 1

sectionWord :: E.Elf -> E.Section -> Word32 -> Word32
sectionWord elf s at = if loaded s then wordAt (E.elfBytes elf) (E.sectionOffset s + at - E.sectionAddress s) else 0

symbolAddress :: E.Elf -> String -> Either String Word32
symbolAddress elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
  [at] -> Right at
  _ -> Left ("the link does not define one " ++ name)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
