-- | Site guards: one instruction inside a stock function replaced by an A32 B to an owned trampoline that computes
-- with MOV and ORR alone, on registers the site leaves dead, and branches back to the next stock instruction. A
-- trampoline in this form touches no memory and no stack and calls nothing. The layer is the bank's own: the stager
-- publishes it whole or not at all, independent of any other guard layer.
module Replacement.Saclac.SiteGuard
  ( SiteGuard (..)
  , siteGuards
  , siteReturn
  , siteReturnSymbol
  , siteBranch
  , Step (..)
  , trampolineSteps
  , runSteps
  , fifoControlStore
  ) where

import qualified A32 as A
import Control.Monad (unless)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import Data.Word (Word32)
import Numeric (showHex)

data SiteGuard = SiteGuard
  { siteAddress :: Word32
  -- ^ The replaced stock instruction.
  , siteFunction :: Word32
  -- ^ Its function's entry.
  , siteStockWord :: Word32
  -- ^ The stock word the publication replaces; any other word there is refused.
  , siteSymbol :: String
  -- ^ The trampoline.
  , siteWritable :: [A.Reg]
  -- ^ The registers the trampoline may write: the replaced instruction's result and registers dead at the site.
  } deriving (Eq, Show)

-- | `driver_write_output_word_1c` (0x64c4e0)'s `orr r3, r3, r1` at 0x64c5e0, the FIFO-control mask (`fifo-control.S`,
-- E-XM1-SPI0-FIFO-CONTROL-UNINITIALISED-150). r3 is what `str r3, [r2]` at 0x64c5e4 stores; from there to the
-- function's `pop {r11, pc}` at 0x64c614 every instruction is unconditional and none reads r12, so r12 and the flags
-- are dead at the site.
siteGuards :: [SiteGuard]
siteGuards = [SiteGuard 0x64c5e0 0x64c4e0 0xe1833001 "xm1_saclac_fifo_control_mask" [A.Reg 3, A.Reg 12]]

-- | The next stock instruction, where the trampoline continues.
siteReturn :: SiteGuard -> Word32
siteReturn guard = siteAddress guard + 4

-- | The linker symbol at `siteReturn`.
siteReturnSymbol :: SiteGuard -> String
siteReturnSymbol guard = "xm1_stock_" ++ showHex (siteReturn guard) ""

-- | The A32 B the stager publishes at the site, to a trampoline at TARGET.
siteBranch :: SiteGuard -> Word32 -> Either String Word32
siteBranch guard target = do
  let delta = toInteger target - toInteger (siteAddress guard) - 8
  unless (target `mod` 4 == 0 && delta >= -0x2000000 && delta < 0x2000000)
    (Left (siteSymbol guard ++ " leaves A32 branch range of 0x" ++ showHex (siteAddress guard) ""))
  pure (0xea000000 .|. (fromInteger (delta `div` 4) .&. 0xffffff))

-- | A trampoline instruction: MOV or ORR under EQ, NE or always, writing a register the site leaves dead.
data Step = Step A.Cond A.DataOp Bool A.Reg A.Reg A.Operand
  deriving (Eq, Show)

-- | The trampoline's words from its symbol address to its end: steps, then one unconditional B to the site's return.
-- Anything else is refused: a load or store (memory, the stack), a call, a write to another register, another
-- condition, operation or operand form.
trampolineSteps :: SiteGuard -> Word32 -> [Word32] -> Either String [Step]
trampolineSteps guard address trampoline = case reverse (zip [address, address + 4 ..] trampoline) of
  [] -> Left (siteSymbol guard ++ " is empty")
  (endAt, endWord) : body -> do
    case A.decode endAt endWord of
      A.Branch (A.Cond 14) False target | target == siteReturn guard -> pure ()
      other -> Left (siteSymbol guard ++ " does not end in B 0x" ++ showHex (siteReturn guard) "" ++ ": " ++ show other)
    mapM step (reverse body)
  where
    step (at, word) = case A.decode at word of
      A.DataProcessing cond op flags rd rn operand
        | cond `elem` [A.Cond 0, A.Cond 1, A.Cond 14]
        , op == A.MOV || (op == A.ORR && plain rn)
        , rd `elem` siteWritable guard
        , admitted operand -> Right (Step cond op flags rd rn operand)
      other -> Left (siteSymbol guard ++ " at 0x" ++ showHex at "" ++ " leaves the site-guard form: " ++ show other)
    plain register = register /= A.sp && register /= A.pc
    admitted operand = case operand of
      A.Immediate _ -> True
      A.ShiftedImmediate register shift _ -> plain register && shift `elem` [A.LSL, A.LSR]
      A.ShiftedRegister {} -> False

-- | The registers after the steps, from REGISTERS at the site. Only Z is modelled, so a step whose condition reads
-- flags no earlier step set is refused.
runSteps :: [Step] -> (A.Reg -> Word32) -> Either String (A.Reg -> Word32)
runSteps = go Nothing
  where
    go _ [] registers = Right registers
    go zero (Step cond op flags rd rn operand : rest) registers = do
      taken <- case (cond, zero) of
        (A.Cond 14, _) -> Right True
        (A.Cond 0, Just z) -> Right z
        (A.Cond 1, Just z) -> Right (not z)
        _ -> Left ("a step under " ++ show cond ++ " before any step set the flags")
      if not taken then go zero rest registers else do
        let value = case op of
              A.MOV -> operandValue registers operand
              _ -> registers rn .|. operandValue registers operand
            registers' register = if register == rd then value else registers register
        go (if flags then Just (value == 0) else zero) rest registers'
    operandValue registers operand = case operand of
      A.Immediate value -> value
      A.ShiftedImmediate register A.LSL amount -> registers register `shiftL` amount
      A.ShiftedImmediate register _ amount -> if amount == 0 then 0 else registers register `shiftR` amount
      A.ShiftedRegister {} -> 0

-- | The word the FIFO-control mask leaves in r3 for the store at 0x64c5e4, from r3 at the site (FIFO_CONTROL's
-- upper half: stock clears the low half at 0x64c5d4/0x64c5d8) and the local in r1: the local ORed in as stock
-- does when its upper half is zero, otherwise 0x3311, the six bits the function sets.
fifoControlStore :: Word32 -> Word32 -> Word32
fifoControlStore upper local
  | local `shiftR` 16 == 0 = upper .|. local
  | otherwise = (upper .&. 0xffff0000) .|. 0x3311
