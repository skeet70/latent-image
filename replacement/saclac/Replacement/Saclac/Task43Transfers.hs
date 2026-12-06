-- | Register values and join points of a function's A32 code, for binding task-43 transfer sites.
module Replacement.Saclac.Task43Transfers
  ( Code (..)
  , codeFrom
  , Produced (..)
  , produce
  , joinPoint
  , computedBranches
  , hex
  ) where

import qualified A32
import Control.Monad (unless, when)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.State.Strict (StateT, evalStateT, get, put)
import Data.Bits (complement, shiftL, (.&.), (.|.))
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)

-- | A function's A32 instructions, outside data, and the in-function sources of each direct branch target.
data Code = Code {codeStart :: Word32, codeInstructions :: M.Map Word32 A32.Instruction, codeBranchesTo :: M.Map Word32 [Word32]}

-- | Code from the function's start and the instruction words at its code addresses.
codeFrom :: Word32 -> [(Word32, Word32)] -> Code
codeFrom start words' = Code start instructions branches
 where
  instructions = M.fromList [(address, A32.decode address word) | (address, word) <- words']
  branches = M.fromListWith (flip (++))
    [(target, [address]) | (address, A32.Branch _ False target) <- M.toList instructions, M.member target instructions]

-- | A value the transfer register holds at the site, and the literal it was loaded from.
data Produced = Produced {producedValue :: Word32, producedLiteral :: Maybe Word32} deriving (Eq, Ord, Show)

-- | Addresses of instructions that branch through a computed address inside the function: a data-processing write
-- to PC, or a PC load or block load not based on SP.
computedBranches :: Code -> [Word32]
computedBranches code =
  [ address | (address, instruction) <- M.toList (codeInstructions code), computed instruction ]
 where
  computed instruction = case instruction of
    A32.DataProcessing _ op _ (A32.Reg 15) _ _ -> op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN]
    A32.Load _ _ _ (A32.Reg 15) (A32.Reg rn) _ _ -> rn /= 13
    A32.LoadMultiple _ (A32.Reg rn) _ _ registers -> A32.Reg 15 `elem` registers && rn /= 13
    _ -> False

-- | The last branch target at or before the site, when at least two paths reach it and every instruction from it
-- to the site falls through.
joinPoint :: Code -> Word32 -> Either String Word32
joinPoint code site = case [target | target <- M.keys (codeBranchesTo code), target <= site] of
  [] -> Left "no branch target precedes the site"
  targets -> do
    let point = maximum targets
        between = [M.lookup address (codeInstructions code) | address <- [point, point + 4 .. site - 4], point < site]
    when (length (predecessors code point) < 2) (Left (hex point ++ " has one incoming path"))
    unless (all (maybe False fallsThrough) between) (Left ("the code from " ++ hex point ++ " does not run straight to the site"))
    pure point

predecessors :: Code -> Word32 -> [Word32]
predecessors code pc =
  [pc - 4 | pc /= codeStart code, Just instruction <- [M.lookup (pc - 4) (codeInstructions code)], fallsThrough instruction]
    ++ M.findWithDefault [] pc (codeBranchesTo code)

fallsThrough :: A32.Instruction -> Bool
fallsThrough instruction = case instruction of
  A32.Branch cond False _ -> not (always cond)
  A32.BranchExchange cond False _ -> not (always cond)
  A32.LoadMultiple cond _ _ _ registers | A32.Reg 15 `elem` registers -> not (always cond)
  A32.Load cond _ _ (A32.Reg 15) _ _ _ -> not (always cond)
  A32.DataProcessing cond op _ (A32.Reg 15) _ _ | op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN] -> not (always cond)
  _ -> True

type Visit = (Word32, Int, Maybe (A32.Cond, Bool))

-- | Every value the register holds at the site, collected over every incoming path within the function. A
-- conditional write splits the path into one where its condition held and one where it did not; earlier
-- conditional instructions under the same flags follow that outcome. `Nothing` when a path reaches the function
-- entry or an instruction whose effect on the register is not tracked, when a loop changes the register, or when
-- the walk exceeds its budget. `wordAt` reads the literal words the code loads.
produce :: (Word32 -> Maybe Word32) -> Code -> Word32 -> Int -> Maybe [Produced]
produce wordAt code site register = case evalStateT (before M.empty 0 Nothing site register) (4096 :: Int) of
  Just values@(_ : _) -> Just (S.toList (S.fromList values))
  _ -> Nothing
 where
  -- `steps` counts the value-producing instructions on the path; a revisit after one means a loop changes the value.
  before :: M.Map Visit Int -> Int -> Maybe (A32.Cond, Bool) -> Word32 -> Int -> StateT Int Maybe [Produced]
  before seen steps assumed pc reg = case M.lookup (pc, reg, assumed) seen of
    Just earlierSteps | earlierSteps == steps -> pure []
                      | otherwise -> lift Nothing
    Nothing -> do
      fuel <- get
      when (fuel <= 0) (lift Nothing)
      put (fuel - 1)
      case predecessors code pc of
        [] -> lift Nothing
        sources -> concat <$> mapM (after (M.insert (pc, reg, assumed) steps seen) steps assumed reg) sources
  after seen steps assumed reg at = case instruction of
    A32.Branch _ True _ | clobbered -> lift Nothing
    A32.BranchExchange _ True _ | clobbered -> lift Nothing
    _ | not (writes reg instruction) -> before seen steps inherited at reg
      | always cond -> value seen steps inherited at instruction
      | otherwise -> case decided of
          Just True -> value seen steps inherited at instruction
          Just False -> before seen steps inherited at reg
          Nothing -> (++) <$> value seen steps (Just (cond, True)) at instruction <*> before seen steps (Just (cond, False)) at reg
   where
    instruction = codeInstructions code M.! at
    cond = condition instruction
    clobbered = reg < 4 || reg == 12 || reg == 14
    -- The flags this instruction reads, and those earlier instructions see, are the ones before it.
    inherited = if setsFlags instruction then Nothing else assumed
    decided = case inherited of
      Just (known, held) | known == cond -> Just held
                         | known == A32.negateCond cond -> Just (not held)
      _ -> Nothing
  value seen steps assumed at instruction = case instruction of
    A32.MoveWide _ _ v -> pure [plain v]
    A32.MoveTop _ (A32.Reg rd) v -> map (\low -> low {producedValue = (v `shiftL` 16) .|. (producedValue low .&. 0xffff)}) <$> source rd
    A32.DataProcessing _ A32.MOV _ _ _ (A32.Immediate v) -> pure [plain v]
    A32.DataProcessing _ A32.MVN _ _ _ (A32.Immediate v) -> pure [plain (complement v)]
    A32.DataProcessing _ A32.MOV _ _ _ (A32.ShiftedImmediate (A32.Reg rm) A32.LSL 0) -> source rm
    A32.DataProcessing _ op _ _ (A32.Reg rn) (A32.Immediate v) | Just f <- arithmetic op -> do
      bases <- if rn == 15 then pure [plain (at + 8)] else source rn
      pure [base {producedValue = f (producedValue base) v} | base <- bases]
    A32.Load _ A32.Word False _ (A32.Reg 15) (A32.OffsetImmediate offset) A32.OffsetOnly -> do
      let literal = fromIntegral (toInteger at + 8 + toInteger offset)
      loaded <- lift (wordAt literal)
      pure [Produced loaded (Just literal)]
    _ -> lift Nothing
   where
    source = before seen (steps + 1) assumed at
  plain v = Produced v Nothing
  arithmetic op = case op of
    A32.ADD -> Just (+)
    A32.SUB -> Just (-)
    A32.ORR -> Just (.|.)
    A32.BIC -> Just (\a b -> a .&. complement b)
    _ -> Nothing

always :: A32.Cond -> Bool
always (A32.Cond c) = c == 14

setsFlags :: A32.Instruction -> Bool
setsFlags instruction = case instruction of
  A32.DataProcessing _ _ flags _ _ _ -> flags
  A32.WriteApplicationFlags _ _ -> True
  A32.Branch _ link _ -> link
  A32.BranchExchange _ link _ -> link
  A32.Compute {} -> True
  A32.Multiply {} -> True
  A32.Rejected _ -> True
  _ -> False

writes :: Int -> A32.Instruction -> Bool
writes register instruction = case instruction of
  A32.DataProcessing _ op _ (A32.Reg rd) _ _ -> rd == register && op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN]
  A32.MoveWide _ (A32.Reg rd) _ -> rd == register
  A32.MoveTop _ (A32.Reg rd) _ -> rd == register
  A32.ReadStatus _ (A32.Reg rd) -> rd == register
  A32.ZeroExtend _ (A32.Reg rd) _ _ _ -> rd == register
  A32.Multiply _ (A32.Reg rd) _ _ _ -> rd == register
  A32.Compute _ destinations -> A32.Reg register `elem` destinations
  A32.Load _ width _ (A32.Reg rt) (A32.Reg rn) _ indexing ->
    rt == register || (width == A32.Dual && rt + 1 == register) || (indexing /= A32.OffsetOnly && rn == register)
  A32.Store _ _ _ (A32.Reg rn) _ indexing -> indexing /= A32.OffsetOnly && rn == register
  A32.LoadMultiple _ (A32.Reg rn) _ writeback registers -> A32.Reg register `elem` registers || (writeback && rn == register)
  A32.StoreMultiple _ (A32.Reg rn) _ writeback _ -> writeback && rn == register
  A32.Branch {} -> False
  A32.BranchExchange {} -> False
  A32.WriteApplicationFlags _ _ -> False
  A32.Hint _ -> False
  _ -> True

condition :: A32.Instruction -> A32.Cond
condition instruction = case instruction of
  A32.DataProcessing c _ _ _ _ _ -> c
  A32.MoveWide c _ _ -> c
  A32.MoveTop c _ _ -> c
  A32.ReadStatus c _ -> c
  A32.ZeroExtend c _ _ _ _ -> c
  A32.Multiply c _ _ _ _ -> c
  A32.Compute c _ -> c
  A32.Load c _ _ _ _ _ _ -> c
  A32.Store c _ _ _ _ _ -> c
  A32.LoadMultiple c _ _ _ _ -> c
  A32.StoreMultiple c _ _ _ _ -> c
  _ -> A32.Cond 15

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
