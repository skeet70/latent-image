{-# LANGUAGE OverloadedStrings #-}

-- | The owned UI's units that are placed in free space of an image: the interface
-- (`//replacement/ui_interface`), the settings on the card (`//replacement/settings_unit`) and the drawing measurement
-- (`//replacement/ui_measure`).
module Replacement.RootTask.UiUnits (interfaceChanges, Capture (..), capture, settingsChanges, StripUse (..), measureChanges) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, call, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

-- | The linked unit over stock's Wi-Fi code, a branch to it at the frame step, and its receives in the loops of the
-- interface task and the owned application task. It holds the shutter where the parent's Root takes the full press and has
-- no capture.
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
  picturesWord <- symbolAddress elf "xm1_ui_takes_pictures"
  placed <- overWifi elf parent (0x12a0000, 0x12e0000)
    [(parentStep, parentFrame), (hookStep, parentFrame), (hookReceive, parentReceive), (parentReceiveWord, parentReceive)
    , (picturesWord, maybe 0 (const 1) (capture parent))]
  frameBranch <- jump frameStep frame
  receiveCall <- call interfaceReceive receive
  applicationCall <- call applicationReceive application
  heldCall <- call applicationHeldReceive application
  pure (placed ++ [ Change at (wordAt parent at) word
                  | (at, word) <- [(frameStep, frameBranch), (interfaceReceive, receiveCall), (applicationReceive, applicationCall)
                                , (applicationHeldReceive, heldCall)] ])
  where
    frameStep = 0x6d7920
    interfaceReceive = 0x11090bc
    receiveWord = 0xebd87095 -- bl 0x725318
    -- The loop's other receive, while stock holds keys back for the tasks that take the pictures.
    applicationHeldReceive = 0xc22fe0
    stockApplicationReceive = 0xdb5124

-- | What carries out a full press.
data Capture
  = StockCapture
  | OwnedCapture
  | EmulatedCapture -- ^ Root's, for the emulator. On a camera it takes no picture.
  deriving (Eq, Show)

-- | Stock's dispatcher, or the capture that Root's image names in 16 characters.
capture :: B.ByteString -> Maybe Capture
capture parent
  | wordAt parent saclacDispatch == 0xe92d4ff0 = Just StockCapture
  | named "XM1:shot=camera " = Just OwnedCapture
  | named "XM1:shot=emulate" = Just EmulatedCapture
  | otherwise = Nothing
  where
    saclacDispatch = 0xefca6c
    named text = not (B.null (snd (B.breakSubstring text parent)))

-- | The receive in the owned application task's loop.
applicationReceive :: Word32
applicationReceive = 0xc23214

-- | The settings unit over stock's Wi-Fi code and its hooks in the application and media tasks.
-- Stock's settings wrappers for record areas 2 and 3 cannot append or erase.
settingsChanges :: E.Elf -> B.ByteString -> Either String [Change]
settingsChanges elf parent = do
  case [s | s <- unitSections elf, E.sectionName s == ".switches"] of
    [s] | E.sectionAddress s == switchBase && E.sectionSize s <= switchBytes && loaded s -> pure ()
    _ -> Left "the settings switches are not in their early carrier"
  forM_ [switchBase, switchBase + 4 .. switchBase + switchBytes - 4] $ \at ->
    unless (wordAt parent at == 0) (Left ("the settings switch carrier is not zero at " ++ hex at))
  receiveWord <- symbolAddress elf "xm1_settings_parent_receive"
  stockIdle <- symbolAddress elf "xm1_stock_idle"
  parentReceive <- maybe (Left "the parent's application task is not owned") Right (branchTarget applicationReceive (wordAt parent applicationReceive))
  idle <- mediaIdle parent
  parentIdle <- maybe (Left "the media task does not call its idle function") Right (branchTarget idle (wordAt parent idle))
  unless (parentIdle == stockIdle) (Left ("the media task's idle function is at " ++ hex parentIdle))
  placed <- overWifi elf parent (0x12f0000, 0x1300000) [(receiveWord, parentReceive)]
  forM_ stockCalls $ \(site, target, _) -> do
    expected <- call site target
    unless (wordAt parent site == expected) (Left ("the parent does not make stock's call at " ++ hex site))
  calls <- mapM (\(site, name) -> (,) site <$> (symbolAddress elf name >>= call site))
    ([(applicationReceive, "xm1_settings_gate"), (idle, "xm1_settings_switch_idle")] ++ [(site, name) | (site, _, name) <- stockCalls])
  unless (wordAt parent append == stockPush || registeredStore) (Left ("the parent's record write starts with " ++ hex (wordAt parent append)))
  skipSnapshot <- jump customAppend 0x6a876c
  guards <- mapM stopWrite
    [ (0x6a81b4, append, 0xe320f000), (customAppend, append, skipSnapshot)
    , (0x6a83ec, erase, 0xe3a00000), (0x6a8be4, erase, 0xe3a00000) ]
  pure (placed ++ guards ++ [Change site (wordAt parent site) word | (site, word) <- calls])
  where
    switchBase = 0xb17f80
    switchBytes = 0x40
    append = 0x6ac7d4
    erase = 0x6ac984
    stockPush = 0xe92d48f0
    customAppend = 0x6a874c
    registeredStore = branchTarget append (wordAt parent append) == Just 0x6acabc && wordAt parent (append + 4) == 0xe92d4ff8
    stopWrite (site, target, replacement) = do
      old <- call site target
      unless (wordAt parent site == old) (Left ("the parent's settings write has changed at " ++ hex site))
      pure (Change site old replacement)
    stockCalls =
      [ (0x61c924, 0x6309c4, "xm1_settings_switch_set_outer"), (0xc2d920, 0xd4fc74, "xm1_settings_commit"), (0xc321dc, 0xd4fc74, "xm1_settings_commit")
      , (0xc32340, 0xd4e4d4, "xm1_settings_reset"), (0x61c914, 0x61daa8, "xm1_settings_switch_restore_named"), (0x61c904, 0x61db18, "xm1_settings_switch_restore_previous") ]

-- | The call of the idle function in the owned media task's loop: the second call after a worker's return, before the
-- branch back.
mediaIdle :: B.ByteString -> Either String Word32
mediaIdle parent = case [ at + 16 | at <- [0xae0000, 0xae0004 .. 0xaea000 - 24], wordAt parent at == blxWorker, isCall (at + 12), isCall (at + 16)
                        , wordAt parent (at + 20) `shiftR` 24 == 0xea ] of
  [site] -> Right site
  sites -> Left ("the parent has " ++ show (length sites) ++ " media task loops")
  where
    blxWorker = 0xe12fff33
    isCall at = wordAt parent at `shiftR` 24 == 0xeb

-- | The unit's words over @[start, end)@ of stock's Wi-Fi code, which no route enters. What it leaves of them becomes trap
-- words. Its sections outside have to be zero in the parent. @bound@ holds the words the stage writes.
overWifi :: E.Elf -> B.ByteString -> (Word32, Word32) -> [(Word32, Word32)] -> Either String [Change]
overWifi elf parent (start, end) bound = do
  let outside = [s | s <- unitSections elf, not (E.sectionAddress s >= start && E.sectionAddress s + E.sectionSize s <= end)]
  forM_ outside $ \s -> unless (all ((== 0) . wordAt parent) (addresses s)) (Left ("the parent uses " ++ hex (E.sectionAddress s)))
  pure [ Change at (wordAt parent at) word | at <- concatMap addresses outside ++ [start, start + 4 .. end - 4]
       , let word = fromMaybe (fromMaybe trapFill (unitWord elf at)) (lookup at bound), word /= wordAt parent at ]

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
    -- State the image does not load has to be zero in the parent.
    free s = if loaded s then [0, trapFill, propertyTrap] else [0]
    propertyTrap = 0xe7f000f0

addresses :: E.Section -> [Word32]
addresses s = [E.sectionAddress s, E.sectionAddress s + 4 .. E.sectionAddress s + E.sectionSize s - 4]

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
