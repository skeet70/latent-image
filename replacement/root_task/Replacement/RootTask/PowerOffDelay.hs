-- | The camera switches off and never sleeps. Stock's two choosers for the power switch and the automatic power-off (event 14)
-- ask `0x633000` for the seconds between sleep and off and take off (screen state 13) only for 0; now they always do, and so does
-- event 15, a lens ring's stand-by position (`0xd356ac`).
module Replacement.RootTask.PowerOffDelay (powerOffDelayChanges) where

import Control.Monad (forM_, unless)
import Data.Bits (complement, rotateR, shiftL, shiftR, testBit, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, wordAt)

-- | Image 4's chooser, then image 5's: the `beq` to state 13 becomes `b`. Then event 15's `bne` to state 12 becomes `nop`.
-- Refused: a parent with another chooser, and one in which the changed image can still reach a store of state 12.
powerOffDelayChanges :: B.ByteString -> Either String ([(Word32, Word32)], [Change])
powerOffDelayChanges boot = do
  forM_ (choosers <> [(at, old) | Change at old _ <- changes]) $ \(at, old) ->
    unless (wordAt boot at == old) (Left ("0x" ++ showHex at " is not stock's word"))
  noSleep changed size
  pure ([], changes)
  where
    size = fromIntegral (B.length boot .&. complement 3)
    changed at
      | at >= size = 0
      | otherwise = fromMaybe (wordAt boot at) (lookup at [(place, new) | Change place _ new <- changes])
    choosers =
      [ (0x6332ec, 0xebffff43), (0x6332f0, 0xe3500000) -- bl 0x633000; cmp r0, #0
      , (0xd354ec, 0xebe3f6c3), (0xd354f0, 0xe3500000)
      , (0xd356d4, 0xe3500001), (0xd356e4, 0xe3a0100d), (0xd356fc, 0xe3a0100c) ] -- cmp r0, #1; mov r1, #13; mov r1, #12
    changes =
      [ Change 0x6332f4 0x0a00000b 0xea00000b
      , Change 0xd354f4 0x0a000018 0xea000018
      , Change 0xd356d8 0x1a000005 0xe320f000 ]

-- | The stores that may put 12 into the next screen state (`0x9500f8`) or the current one (`0x9500ec`) are the known ones, and
-- stock's three of 12 and its two uncalled setters lie in code that nothing enters. Blind to block copies, `stm`,
-- Thumb code, an address handed to another function, a value that comes in by a branch into the 24 instructions read, and one
-- set before them.
noSleep :: (Word32 -> Word32) -> Word32 -> Either String ()
noSleep at size = do
  let found = filter (stateStore at) [0x100, 0x104 .. size - 4]
  unless (found == map fst knownStores) (Left ("the stores that may hold the sleep state are " ++ unwords (map hex found)))
  forM_ [store | (store, Closed) <- knownStores] $ \store -> unless (dead store) (Left (hex store ++ " lies outside the closed code"))
  forM_ closed $ \(start, _) -> unless (leaves (at (start - 4))) (Left ("the code before " ++ hex start ++ " runs on into it"))
  forM_ [0, 4 .. size - 4] $ \pc -> do
    let word = at pc
        entered = maybe False dead (branchTarget pc word) && word < 0xf0000000 && not (dead pc) && map at [pc, pc + 4, pc + 8] /= thumb
        pointer = word .&. 3 == 0 && dead word
    unless (not entered && not pointer) (Left (hex pc ++ " leads into the closed code"))
  where
    dead address = any (\(start, end) -> address >= start && address < end) closed
    leaves word = word .&. 0xff000000 == 0xea000000 || word .&. 0xffff8000 == 0xe8bd8000 || word == 0xe12fff1e
    hex address = "0x" ++ showHex address ""

-- | A `str`, `strb` or `strh` at @pc@ to either word, by its offset from `0x944580` in a register or by its own address, whose value
-- may be 12.
stateStore :: (Word32 -> Word32) -> Word32 -> Bool
stateStore at pc = store && (byRegister || byAddress) && any (`elem` [Nothing, Just 12]) (values 12)
  where
    word = at pc
    condition = word `shiftR` 28
    values shift = constants at condition pc (word `shiftR` shift .&. 15)
    store = condition /= 15 && word .&. 0x00100000 == 0
    byRegister = (word .&. 0x0e000ff0 == 0x06000000 || word .&. 0x0e400ff0 == 0x000000b0) && any (`elem` [Just 0xbb6c, Just 0xbb78]) (values 0 <> values 16)
    byAddress
      | word .&. 0x0e000000 == 0x04000000 = named (word .&. 0xfff)
      | word .&. 0x0e4000f0 == 0x004000b0 = named (word `shiftR` 4 .&. 0xf0 .|. word .&. 15)
      | otherwise = False
    named offset = or [(if testBit word 23 then base + offset else base - offset) .&. 0x3ffffffc `elem` [0x9500ec, 0x9500f8] | Just base <- values 16]

-- | What a register may hold at @pc@, `Nothing` for a value that is not a constant, from the ARM instructions before it. An
-- instruction under the reader's condition, or under the other half of one already met, ends the search.
constants :: (Word32 -> Word32) -> Word32 -> Word32 -> Word32 -> [Maybe Word32]
constants at reader = go (24 :: Int) []
  where
    go left met pc register
      | left == 0 || pc < 4 = [Nothing]
      | condition == 15 || (reader /= 14 && condition == reader `xor` 1) = next
      | otherwise = maybe next (<> [other | not final, other <- go (left - 1) (condition : met) before register]) set
      where
        before = pc - 4
        word = at before
        condition = word `shiftR` 28
        final = condition == 14 || condition == reader || condition `xor` 1 `elem` met
        next = go (left - 1) met before register
        target = word `shiftR` 12 .&. 15
        source = go (left - 1) met before
        half = word `shiftR` 4 .&. 0xf000 .|. word .&. 0xfff
        immediate = (word .&. 0xff) `rotateR` fromIntegral (2 * (word `shiftR` 8 .&. 15))
        operation = word `shiftR` 21 .&. 15
        multiply = not (testBit word 25) && word .&. 0x90 == 0x90
        set = case word `shiftR` 25 .&. 7 of
          1 | word .&. 0x0ff00000 == 0x03000000, target == register -> Just [Just half]
            | word .&. 0x0ff00000 == 0x03400000, target == register -> Just (map (fmap (\low -> half `shiftL` 16 .|. low .&. 0xffff)) (source register))
            | target == register, operation == 13 -> Just [Just immediate]
            | target == register, operation == 4 -> Just (map (fmap (+ immediate)) (source (word `shiftR` 16 .&. 15)))
            | target == register, operation == 2 -> Just (map (fmap (subtract immediate)) (source (word `shiftR` 16 .&. 15)))
            | target == register, operation `notElem` [8 .. 11] -> Just [Nothing]
          0 | multiply, register `elem` [target, word `shiftR` 16 .&. 15] -> Just [Nothing]
            | not multiply, target == register, operation `notElem` [8 .. 11] -> Just [Nothing]
          2 | word .&. 0x0f7f0000 == 0x051f0000, target == register ->
                Just [Just (at (if testBit word 23 then before + 8 + word .&. 0xfff else before + 8 - word .&. 0xfff))]
          kind
            | kind `elem` [2, 3], testBit word 20, target == register -> Just [Nothing]
            | kind == 4, testBit word 20, testBit word (fromIntegral register) -> Just [Nothing]
            | kind == 5, testBit word 24, register `elem` [0, 1, 2, 3, 12] -> Just [Nothing]
            | kind == 5, not (testBit word 24), condition == 14 -> Just [Nothing]
          _ -> Nothing

data Store = Closed | Commit deriving (Eq)

-- | Stock's three of state 12, its two setters that nothing calls, and `Commit`, the step from the next state to the current one.
knownStores :: [(Word32, Store)]
knownStores =
  [ (0x633350, Closed), (0x634fa0, Closed), (0x63500c, Closed), (0x639790, Commit), (0xd355ac, Closed), (0xd35704, Closed) ]

-- | What the three changes cut off, the two choosers' conditions and state 12's three blocks, and the two setters.
closed :: [(Word32, Word32)]
closed =
  [ (0x6332f8, 0x633328), (0x633340, 0x633358), (0x634f8c, 0x634fb0), (0x634ff8, 0x63501c), (0xd354f8, 0xd3555c), (0xd35574, 0xd355b4)
  , (0xd356f4, 0xd35708) ]

-- | Three words of the owned Thumb code, the first of which reads as an ARM branch into the closed code. The search reads
-- every word as ARM.
thumb :: [Word32]
thumb = [0xeb06d00a, 0xf8360185, 0x78890025]
