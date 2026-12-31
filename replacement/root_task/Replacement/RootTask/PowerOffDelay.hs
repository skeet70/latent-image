-- | The camera switches off and never sleeps. Stock's two choosers for the power switch and the automatic power-off (event 14)
-- ask `0x633000` for the seconds between sleep and off and take off (screen state 13) only for 0; now they always do, and so does
-- event 15, a lens ring's stand-by position (`0xd356ac`).
module Replacement.RootTask.PowerOffDelay (powerOffDelayChanges) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe, listToMaybe, mapMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, wordAt)

-- | Image 4's chooser, then image 5's: the `beq` to state 13 becomes `b`. Then event 15's `bne` to state 12 becomes `nop`.
-- Refused: a parent with another chooser, and one in which the changed image can still reach a store of state 12.
powerOffDelayChanges :: B.ByteString -> Either String ([(Word32, Word32)], [Change])
powerOffDelayChanges boot = do
  forM_ (choosers <> [(at, old) | Change at old _ <- changes]) $ \(at, old) ->
    unless (wordAt boot at == old) (Left ("0x" ++ showHex at " is not stock's word"))
  noSleep (\at -> fromMaybe (wordAt boot at) (lookup at [(changed, new) | Change changed _ new <- changes])) (fromIntegral (B.length boot))
  pure ([], changes)
  where
    choosers =
      [ (0x6332ec, 0xebffff43), (0x6332f0, 0xe3500000) -- bl 0x633000; cmp r0, #0
      , (0xd354ec, 0xebe3f6c3), (0xd354f0, 0xe3500000)
      , (0xd356d4, 0xe3500001), (0xd356e4, 0xe3a0100d), (0xd356fc, 0xe3a0100c) ] -- cmp r0, #1; mov r1, #13; mov r1, #12
    changes =
      [ Change 0x6332f4 0x0a00000b 0xea00000b
      , Change 0xd354f4 0x0a000018 0xea000018
      , Change 0xd356d8 0x1a000005 0xe320f000 ]

-- | The stores of 12 to the next screen state (`0x9500f8`) or the current one (`0x9500ec`) are stock's three, and each lies in
-- code that nothing enters.
noSleep :: (Word32 -> Word32) -> Word32 -> Either String ()
noSleep at size = do
  let found = [store | store <- [0x40, 0x44 .. size - 4], stateStore store]
  unless (found == map fst knownStores) (Left ("the sleep state's stores are " ++ unwords (map hex found)))
  forM_ [store | (store, Sleep) <- knownStores] $ \store -> unless (dead store) (Left (hex store ++ " lies outside the closed code"))
  forM_ closed $ \(start, _) -> unless (leaves (at (start - 4))) (Left ("the code before " ++ hex start ++ " runs on into it"))
  forM_ [0, 4 .. size - 4] $ \pc -> do
    let word = at pc
        entered = maybe False dead (branchTarget pc word) && word < 0xf0000000 && not (dead pc) && pc /= thumb
        pointer = word .&. 3 == 0 && dead word
    unless (not entered && not pointer) (Left (hex pc ++ " leads into the closed code"))
  where
    dead address = any (\(start, end) -> address >= start && address < end) closed
    leaves word = word .&. 0xff000000 == 0xea000000 || word .&. 0xffff8000 == 0xe8bd8000
    -- `str rt, [rn, rm]` with rm the state's offset from 0x944580 and rt 12 or no constant.
    stateStore pc =
      isStore && offset `elem` [Just 0xbb78, Just 0xbb6c] && value `elem` [Nothing, Just 12]
      where
        word = at pc
        isStore = word < 0xf0000000 && word .&. 0x0ff00ff0 == 0x07800000
        before = [at (pc - 4 * back) | back <- [1 .. 12]]
        register = word `shiftR` 12 .&. 15
        value = listToMaybe [other .&. 0xfff | other <- before, other < 0xf0000000, other .&. 0x0ffff000 == 0x03a00000 .|. register * 0x1000]
        offset = listToMaybe (mapMaybe (movw (word .&. 15)) before)
    movw register word
      | word < 0xf0000000 && word .&. 0x0ff00000 == 0x03000000 && word `shiftR` 12 .&. 15 == register =
          Just (word `shiftR` 4 .&. 0xf000 .|. word .&. 0xfff)
      | otherwise = Nothing
    hex address = "0x" ++ showHex address ""

data Store = Sleep | Other deriving (Eq)

-- | `Other`: two setters that nothing calls, the copy to `0x9500fc`, and the step from the next state to the current one.
knownStores :: [(Word32, Store)]
knownStores =
  [ (0x633350, Sleep), (0x634fa0, Other), (0x63500c, Other), (0x637578, Other), (0x639790, Other), (0xd355ac, Sleep), (0xd35704, Sleep) ]

-- | What the three changes cut off: the two choosers' conditions and state 12's three blocks.
closed :: [(Word32, Word32)]
closed = [(0x6332f8, 0x633328), (0x633340, 0x633358), (0xd354f8, 0xd3555c), (0xd35574, 0xd355b4), (0xd356f4, 0xd35708)]

-- | A Thumb word that reads as an ARM branch into the closed code.
thumb :: Word32
thumb = 0xb814ec
