{-# LANGUAGE OverloadedStrings #-}
-- How each movw/movt formation of a RowCensus run uses its value: the instructions after the formation that
-- read the formed register, up to its overwrite or the end of straight-line code.
-- Usage: formation-use FFBOOT CENSUS_JSON ENTRIES > uses.json (FFBOOT offset = guest address; ENTRIES comma-separated hex).
module Main (main) where

import qualified A32
import Data.Aeson ((.:), (.=))
import qualified Data.Aeson as J
import qualified Data.Aeson.Types as J
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.List (nub)
import Data.Word (Word32)
import Numeric (readHex, showHex)
import qualified StackWalk as W
import System.Environment (getArgs)
import System.Exit (die)

data Use
  = -- | Added to, or indexing from, another register that is not pc.
    StructOffset
  | -- | Compared or tested.
    Compared
  | -- | Stored to memory as a value.
    StoredValue
  | -- | Passed in r0-r3 to a call.
    CallArgument
  | -- | Branched to.
    BranchTarget
  | -- | Read some other way.
    OtherRead
  deriving (Eq, Show)

data Class = Offset | Constant | CodeReference | Unclassified deriving (Eq, Show)

hex :: Word32 -> String
hex v = "0x" ++ showHex v ""

word32 :: B.ByteString -> Word32 -> Word32
word32 bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (fromIntegral at + i))) 0 [0 .. 3]

operandRegs :: A32.Operand -> [A32.Reg]
operandRegs operand = case operand of
  A32.Immediate _ -> []
  A32.ShiftedImmediate r _ _ -> [r]
  A32.ShiftedRegister r _ s -> [r, s]

offsetRegs :: A32.Offset -> [A32.Reg]
offsetRegs offset = case offset of
  A32.OffsetImmediate _ -> []
  A32.OffsetRegister _ r _ _ -> [r]

-- | Whether a callee reads one of the registers before writing it, in its straight-line entry code; a push to sp
-- saves rather than reads.
calleeReads :: B.ByteString -> Word32 -> [A32.Reg] -> Bool
calleeReads image entry registers = go entry registers (32 :: Int)
  where
    go _ [] _ = False
    go _ _ 0 = True
    go at live left =
      let word = word32 image at
          instruction = A32.decode at word
          saves = case instruction of
            A32.StoreMultiple _ base _ True _ -> base == A32.sp
            _ -> False
       in if not saves && useOf image live instruction /= Nothing then True
          else if ends instruction || isBranch instruction then False
          else go (at + 4) (filter (`notElem` W.writes at word) live) (left - 1)
    isBranch instruction = case instruction of
      A32.Branch {} -> True
      A32.BranchExchange {} -> True
      _ -> False

-- | The use an instruction makes of the tracked registers, if it reads one.
useOf :: B.ByteString -> [A32.Reg] -> A32.Instruction -> Maybe Use
useOf image held instruction = case instruction of
  A32.DataProcessing _ op _ _ rn operand
    | op `elem` [A32.CMP, A32.CMN, A32.TST, A32.TEQ], any tracked (rn : operandRegs operand) -> Just Compared
    | op `elem` [A32.ADD, A32.SUB, A32.RSB], any tracked sources, any (\r -> not (tracked r) && r /= A32.pc) sources -> Just StructOffset
    | any tracked sources -> Just OtherRead
    where sources = [rn | op `notElem` [A32.MOV, A32.MVN]] ++ operandRegs operand
  A32.Load _ _ _ _ base offset _
    | any tracked (base : offsetRegs offset) -> Just (if any (not . tracked) (filter (/= A32.pc) (base : offsetRegs offset)) then StructOffset else OtherRead)
  A32.Store _ _ rt base offset _
    | any tracked (base : offsetRegs offset) && any (not . tracked) (filter (/= A32.pc) (base : offsetRegs offset)) -> Just StructOffset
    | tracked rt -> Just StoredValue
    | any tracked (base : offsetRegs offset) -> Just OtherRead
  A32.StoreMultiple _ _ _ _ regs | any tracked regs -> Just StoredValue
  A32.BranchExchange _ _ r | tracked r -> Just BranchTarget
  A32.Branch _ True target
    | arguments@(_ : _) <- filter tracked [A32.Reg n | n <- [0 .. 3]], calleeReads image target arguments -> Just CallArgument
  A32.Multiply _ _ a b c | any tracked (a : b : maybe [] pure c) -> Just OtherRead
  _ -> Nothing
  where tracked r = r `elem` held

-- | Copies keep the value tracked; other writes end it.
afterInstruction :: [A32.Reg] -> Word32 -> Word32 -> A32.Instruction -> [A32.Reg]
afterInstruction held address word instruction = case instruction of
  A32.DataProcessing _ A32.MOV _ rd _ (A32.ShiftedImmediate source A32.LSL 0) | source `elem` held -> nub (rd : held)
  _ -> filter (`notElem` W.writes address word) held

ends :: A32.Instruction -> Bool
ends instruction = case instruction of
  A32.Branch (A32.Cond 14) False _ -> True
  A32.BranchExchange (A32.Cond 14) False _ -> True
  A32.LoadMultiple _ _ _ _ regs -> A32.pc `elem` regs
  A32.Load _ _ _ rt _ _ _ -> rt == A32.pc
  A32.DataProcessing _ _ _ rd _ _ -> rd == A32.pc
  _ -> False

trace :: B.ByteString -> Word32 -> A32.Reg -> [(Word32, Use)]
trace image site register = go (site + 4) [register] (32 :: Int)
  where
    go _ [] _ = []
    go _ _ 0 = []
    go at held left =
      let word = word32 image at
          instruction = A32.decode at word
          here = maybe [] (\u -> [(at, u)]) (useOf image held instruction)
       in if ends instruction then here else here ++ go (at + 4) (afterInstruction held at word instruction) (left - 1)

classOf :: [Use] -> Class
classOf uses
  | BranchTarget `elem` uses = CodeReference
  | null uses = Unclassified
  | all (== StructOffset) uses = Offset
  | all (`elem` [Compared, CallArgument]) uses = Constant
  | otherwise = Unclassified

parseHex :: String -> Word32
parseHex text = case readHex (dropWhile (`elem` ("0x" :: String)) text) of
  [(n, "")] -> n
  _ -> error ("bad hex " ++ text)

main :: IO ()
main = do
  args <- getArgs
  (imagePath, censusPath, entryList) <- case args of
    [a, b, c] -> pure (a, b, c)
    _ -> die "usage: formation-use FFBOOT CENSUS_JSON ENTRIES"
  image <- B.readFile imagePath
  census <- J.eitherDecodeFileStrict censusPath >>= either die pure
  let entries = map parseHex (words (map (\c -> if c == ',' then ' ' else c) entryList))
      rows = either error id (J.parseEither (\o -> o .: "references") census) :: [J.Object]
      field name o = either error id (J.parseEither (.: name) o) :: String
      formations = [(parseHex (field "site" o), parseHex (field "target" o), field "row" o) | o <- rows, field "kind" o == ("formation" :: String)]
      describe (site, target, row) =
        let register = case A32.decode site (word32 image site) of
              A32.MoveTop _ r _ -> r
              A32.MoveWide _ r _ -> r
              other -> error ("formation site " ++ hex site ++ " is not movw/movt: " ++ show other)
            uses = trace image site register
            cls = if target `elem` entries && classOf (map snd uses) /= Offset then "entry-value" else show (classOf (map snd uses))
         in J.object ["site" .= hex site, "value" .= hex target, "row" .= row, "register" .= A32.regName register, "class" .= (cls :: String),
                      "uses" .= [J.object ["at" .= hex at, "use" .= show use] | (at, use) <- uses]]
  L.putStrLn (J.encode (map describe formations))
