module RegisterWalk (walkStates, continuingWrites) where

import qualified A32 as A
import Data.Bits ((.&.), shiftR, testBit)
import qualified Data.Map.Strict as M
import Data.Word (Word32)

-- | Visits code from each entry not yet reached, starting it in the initial state. The step gives the
-- successors and the results at an address in a state. An address keeps up to eight distinct incoming
-- states; a further state is met with every kept one.
walkStates :: (Ord a, Eq s) => (s -> s -> s) -> s -> (a -> s -> ([(a, s)], [r])) -> [a] -> [r]
walkStates meet initial step = go M.empty []
  where
    go _ [] [] = []
    go seen [] (entry : entries)
      | M.member entry seen = go seen [] entries
      | otherwise = go seen [(entry, initial)] entries
    go seen ((address, incoming) : rest) entries =
      let states = M.findWithDefault [] address seen
          state = if length states < 8 then incoming else foldr meet incoming states
       in if state `elem` states then go seen rest entries else
            let (next, found) = step address state
             in found ++ go (M.insert address (state : states) seen) (next ++ rest) entries

-- | Core registers written by a rejected transfer after which execution continues at the next word:
-- barriers, CPS and MSR write none; MRC writes Rt (APSR when Rt is the PC), MRRC Rt and Rt2, LDC/STC
-- with writeback their base; MRS writes Rd; LDREX/STREX/SWP write Rt (and Rt + 1 for LDREXD).
continuingWrites :: Word32 -> A.Forbidden -> Maybe [A.Reg]
continuingWrites word reason = case reason of
  A.Barrier -> Just []
  A.InterruptMask -> Just []
  A.SystemRegister -> Just (if testBit word 21 then [] else [A.Reg rt])
  A.Exclusive
    | word == 0xf57ff01f -> Just []
    | word .&. 0x0ff00fff == 0x01b00f9f -> Just [A.Reg rt, A.Reg (rt + 1)]
    | otherwise -> Just [A.Reg rt]
  A.Coprocessor _
    | word .&. 0x0f000010 == 0x0e000010 -> Just [A.Reg rt | testBit word 20, rt /= 15]
    | word .&. 0x0fe00000 == 0x0c400000 -> Just (if testBit word 20 then [A.Reg rt, A.Reg rn] else [])
    | word .&. 0x0e000000 == 0x0c000000 -> Just [A.Reg rn | testBit word 21]
    | otherwise -> Just []
  _ -> Nothing
  where
    rt = fromIntegral ((word `shiftR` 12) .&. 15)
    rn = fromIntegral ((word `shiftR` 16) .&. 15)
