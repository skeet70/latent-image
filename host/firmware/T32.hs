-- | Thumb-2 forms (ARMv7-R) in the terms of `A32.Instruction`, for the stack bound. An encoding outside the tables here
-- decodes to `Rejected Unadmitted`; the caller refuses it.
module T32
  ( Decoded (..)
  , ItState
  , outsideIt
  , wide
  , decode
  ) where

import A32 (Cond (..), Instruction (..), Reg (..))
import qualified A32
import Data.Bits (complement, rotateR, shiftL, shiftR, testBit, xor, (.&.), (.|.))
import Data.Int (Int32)
import Data.Word (Word32)

data Decoded = Decoded
  { decodedBytes :: Word32
  , -- | A 32-bit encoding has its first halfword in the high half.
    decodedWord :: Word32
  , decodedInstruction :: Instruction
  }
  deriving (Eq, Show)

-- | ITSTATE: the condition in bits 7:4 and the rest of the mask in bits 3:0; 0 outside an IT block.
newtype ItState = ItState Word32 deriving (Eq, Ord, Show)

outsideIt :: ItState
outsideIt = ItState 0

advance :: ItState -> ItState
advance (ItState state)
  | state .&. 7 == 0 = ItState 0
  | otherwise = ItState ((state .&. 0xe0) .|. ((state `shiftL` 1) .&. 0x1f))

-- | A first halfword that starts a 32-bit encoding.
wide :: Word32 -> Bool
wide first = first `shiftR` 11 >= 0x1d

-- | The instruction at the address and the state after it. The second halfword is read only for a 32-bit encoding.
decode :: ItState -> Word32 -> Word32 -> Word32 -> (Decoded, ItState)
decode state@(ItState bits) address first second
  | wide first = (Decoded 4 (first `shiftL` 16 .|. second) (decodeWide cond address first second), advance state)
  | first .&. 0xff00 == 0xbf00 && first .&. 0xf /= 0 =
      if bits == 0 then (Decoded 2 first (Hint always), ItState (first .&. 0xff)) else (Decoded 2 first unadmitted, outsideIt)
  | otherwise = (Decoded 2 first (decodeNarrow cond address first), advance state)
  where
    cond = if bits == 0 then always else Cond (bits `shiftR` 4)

always :: Cond
always = Cond 14

unadmitted :: Instruction
unadmitted = Rejected A32.Unadmitted

field :: Word32 -> Int -> Int -> Word32
field value high low = (value `shiftR` low) .&. ((1 `shiftL` (high - low + 1)) - 1)

reg :: Word32 -> Int -> Int -> Reg
reg value high low = Reg (fromIntegral (field value high low))

registers :: Word32 -> [Reg]
registers list = [Reg n | n <- [0 .. 15], testBit list n]

copy :: Cond -> Reg -> Reg -> Instruction
copy cond to from = DataProcessing cond A32.MOV False to (Reg 0) (A32.ShiftedImmediate from A32.LSL 0)

signed :: Int -> Word32 -> Word32
signed width value = fromIntegral ((fromIntegral (value `shiftL` (32 - width)) :: Int32) `shiftR` (32 - width))

displaced :: Word32 -> Int -> Word32 -> Word32
displaced address width offset = address + 4 + signed width offset

decodeNarrow :: Cond -> Word32 -> Word32 -> Instruction
decodeNarrow cond address first = case first `shiftR` 11 of
  0x05 -> compares
  op | op <= 0x03 -> Compute cond [low 2]
     | op <= 0x07 -> Compute cond [low 10]
  0x08
    | not (testBit first 10) -> if field first 9 6 `elem` [8, 10, 11] then compares else Compute cond [low 2]
    | otherwise -> case field first 9 8 of
        0 | high == A32.sp || high == A32.pc -> DataProcessing cond A32.ADD False high high (A32.ShiftedImmediate source A32.LSL 0)
          | otherwise -> Compute cond [high]
        1 -> compares
        2 -> copy cond high source
        _ | first .&. 7 == 0 -> BranchExchange cond (testBit first 7) source
          | otherwise -> unadmitted
  0x09 -> load A32.Word (low 10) A32.pc (4 * field first 7 0)
  0x0a -> store (if testBit first 9 then A32.Half else if testBit first 10 then A32.Byte else A32.Word) (low 2) (low 5) indexed
  0x0b
    | field first 10 9 == 3 -> loaded A32.Half (low 2) (low 5) indexed
    | otherwise -> loaded (case field first 10 9 of 0 -> A32.Word; 1 -> A32.Half; _ -> A32.Byte) (low 2) (low 5) indexed
  0x0c -> store A32.Word (low 2) (low 5) (A32.OffsetImmediate (immediate5 4))
  0x0d -> loaded A32.Word (low 2) (low 5) (A32.OffsetImmediate (immediate5 4))
  0x0e -> store A32.Byte (low 2) (low 5) (A32.OffsetImmediate (immediate5 1))
  0x0f -> loaded A32.Byte (low 2) (low 5) (A32.OffsetImmediate (immediate5 1))
  0x10 -> store A32.Half (low 2) (low 5) (A32.OffsetImmediate (immediate5 2))
  0x11 -> loaded A32.Half (low 2) (low 5) (A32.OffsetImmediate (immediate5 2))
  0x12 -> store A32.Word (low 10) A32.sp (A32.OffsetImmediate (fromIntegral (4 * field first 7 0)))
  0x13 -> load A32.Word (low 10) A32.sp (4 * field first 7 0)
  0x14 -> Compute cond [low 10]
  0x15 -> DataProcessing cond A32.ADD False (low 10) A32.sp (A32.Immediate (4 * field first 7 0))
  0x16 -> miscellaneous
  0x17 -> miscellaneous
  0x18 -> StoreMultiple cond (low 10) A32.IncrementAfter True (registers (field first 7 0))
  0x19 -> LoadMultiple cond (low 10) A32.IncrementAfter (low 10 `notElem` registers (field first 7 0)) (registers (field first 7 0))
  op | op <= 0x1b -> case field first 11 8 of
         14 -> Rejected A32.UndefinedEncoding
         15 -> Rejected A32.SupervisorCall
         branch | cond == always -> Branch (Cond branch) False (displaced address 9 (2 * field first 7 0))
         _ -> unadmitted
  0x1c -> Branch cond False (displaced address 12 (2 * field first 10 0))
  _ -> unadmitted
  where
    low at = reg first at (at - 2)
    high = Reg (fromIntegral (field first 7 7 * 8 + field first 2 0))
    source = reg first 6 3
    compares = Compute cond []
    indexed = A32.OffsetRegister True (low 8) A32.LSL 0
    immediate5 :: Word32 -> Int32
    immediate5 scale = fromIntegral (scale * field first 10 6)
    store width value base offset = Store cond width value base offset A32.OffsetOnly
    loaded width value base offset = Load cond width False value base offset A32.OffsetOnly
    load width value base offset = loaded width value base (A32.OffsetImmediate (fromIntegral offset))
    adjust op = DataProcessing cond op False A32.sp A32.sp (A32.Immediate (4 * field first 6 0))
    miscellaneous
      | first .&. 0xff80 == 0xb000 = adjust A32.ADD
      | first .&. 0xff80 == 0xb080 = adjust A32.SUB
      | first .&. 0xf500 == 0xb100 =
          if cond == always
            then Branch (Cond (field first 11 11)) False (address + 4 + 2 * (32 * field first 9 9 + field first 7 3))
            else unadmitted
      | first .&. 0xff00 == 0xb200 = Compute cond [low 2]
      | first .&. 0xfe00 == 0xb400 = StoreMultiple cond A32.sp A32.DecrementBefore True (registers (field first 7 0 .|. field first 8 8 `shiftL` 14))
      | first .&. 0xfe00 == 0xbc00 = LoadMultiple cond A32.sp A32.IncrementAfter True (registers (field first 7 0 .|. field first 8 8 `shiftL` 15))
      | first .&. 0xffe8 == 0xb660 = Rejected A32.InterruptMask
      | first .&. 0xff00 == 0xba00 && field first 7 6 /= 2 = Compute cond [low 2]
      | first .&. 0xff00 == 0xbe00 = Rejected A32.Breakpoint
      | first .&. 0xff0f == 0xbf00 = case field first 7 4 of
          0 -> Hint cond
          1 -> Hint cond
          n | n <= 4 -> Rejected A32.WaitForEvent
          _ -> unadmitted
      | otherwise = unadmitted

decodeWide :: Cond -> Word32 -> Word32 -> Word32 -> Instruction
decodeWide cond address first second = case field first 12 11 of
  1 | testBit first 10 -> coprocessor
    | testBit first 9 -> dataProcessing (A32.ShiftedImmediate rm shift amount)
    | testBit first 6 -> dualOrExclusive
    | otherwise -> multiple
  2 | testBit second 15 -> control
    | testBit first 9 -> plainImmediate
    | otherwise -> dataProcessing (A32.Immediate expanded)
  3 | testBit first 10 -> coprocessor
    | not (testBit first 9) -> single
    | not (testBit first 8) -> if field second 15 12 == 15 then result [rd] else unadmitted
    | not (testBit first 7) -> result [rd]
    | field first 6 4 `elem` [1, 3] -> result [rd]
    | otherwise -> result [rt, rd]
  _ -> unadmitted
  where
    rn = reg first 3 0
    rt = reg second 15 12
    rd = reg second 11 8
    rm = reg second 3 0
    result destinations
      | any (`elem` [A32.sp, A32.pc]) destinations = unadmitted
      | otherwise = Compute cond destinations
    shift = [A32.LSL, A32.LSR, A32.ASR, A32.ROR] !! fromIntegral (field second 5 4)
    amount = fromIntegral (field second 14 12 * 4 + field second 7 6)
    imm12 = field first 10 10 * 2048 + field second 14 12 * 256 + field second 7 0
    expanded
      | field imm12 11 10 == 0 = let byte = field imm12 7 0 in case field imm12 9 8 of
          0 -> byte
          1 -> byte * 0x00010001
          2 -> byte * 0x01000100
          _ -> byte * 0x01010101
      | otherwise = (0x80 .|. field imm12 6 0) `rotateR` fromIntegral (field imm12 11 7)
    coprocessor
      | testBit first 9 && testBit first 8 = Rejected (A32.Coprocessor 10)
      | otherwise = Rejected (A32.Coprocessor (fromIntegral (field second 11 8)))
    dataProcessing operand = case field first 8 5 of
      op | rd == A32.pc -> if testBit first 4 && op `elem` [0, 4, 8, 13] then Compute cond [] else unadmitted
      8 -> move A32.ADD
      13 -> move A32.SUB
      2 | rn == A32.pc -> DataProcessing cond A32.MOV (testBit first 4) rd (Reg 0) operand
      op | op `elem` [0, 1, 2, 3, 4, 10, 11, 14] || op == 6 && testBit first 9 -> result [rd]
      _ -> unadmitted
      where move op = DataProcessing cond op (testBit first 4) rd rn operand
    plainImmediate = case field first 8 4 of
      0x00 | rn == A32.pc -> result [rd]
           | otherwise -> DataProcessing cond A32.ADD False rd rn (A32.Immediate imm12)
      0x0a | rn == A32.pc -> result [rd]
           | otherwise -> DataProcessing cond A32.SUB False rd rn (A32.Immediate imm12)
      op | op `elem` [0x04, 0x0c] && rd `notElem` [A32.sp, A32.pc] -> (if op == 0x04 then MoveWide else MoveTop) cond rd (field first 3 0 * 4096 + imm12)
         | op `elem` [0x10, 0x12, 0x14, 0x16, 0x18, 0x1a, 0x1c] -> result [rd]
      _ -> unadmitted
    multiple = case (field first 8 7, testBit first 4) of
      (1, True) -> LoadMultiple cond rn A32.IncrementAfter writeback list
      (1, False) -> StoreMultiple cond rn A32.IncrementAfter writeback list
      (2, True) -> LoadMultiple cond rn A32.DecrementBefore writeback list
      (2, False) -> StoreMultiple cond rn A32.DecrementBefore writeback list
      (_, _) -> Rejected A32.ExceptionReturn
      where
        writeback = testBit first 5
        list = registers second
    dualOrExclusive
      | testBit first 8 || testBit first 5 = dual
      | not (testBit first 7) = exclusive [if testBit first 4 then rt else rd]
      | field second 7 5 == 0 && testBit first 4 =
          Load cond A32.Word False A32.pc rn (A32.OffsetRegister True rm A32.LSL (fromIntegral (field second 4 4))) A32.OffsetOnly
      | field second 7 4 `elem` [4, 5] = exclusive [if testBit first 4 then rt else rm]
      | field second 7 4 == 7 = exclusive (if testBit first 4 then [rt, rd] else [rm])
      | otherwise = unadmitted
    exclusive destinations
      | any (`elem` [A32.sp, A32.pc]) destinations = unadmitted
      | otherwise = Rejected A32.Exclusive
    dual
      | testBit first 4 && any (`elem` [A32.sp, A32.pc]) [rt, rd] = unadmitted
      | testBit first 4 = Load cond A32.Dual False rt rn offset indexing
      | otherwise = Store cond A32.Dual rt rn offset indexing
      where
        offset = A32.OffsetImmediate (direction (testBit first 7) (4 * field second 7 0))
        indexing = indexed (testBit first 8) (testBit first 5)
    direction up value = if up then fromIntegral value else negate (fromIntegral value) :: Int32
    indexed before writeback
      | not before = A32.PostIndexed
      | writeback = A32.PreIndexed
      | otherwise = A32.OffsetOnly
    width = case field first 6 5 of 0 -> Just A32.Byte; 1 -> Just A32.Half; 2 -> Just A32.Word; _ -> Nothing
    single = case width of
      _ | field first 8 8 == 1 && not (testBit first 4) -> Rejected (A32.Coprocessor 10)
      Nothing -> unadmitted
      Just size
        | not (testBit first 4) -> if rn == A32.pc || rt == A32.pc then unadmitted else address' (Store cond size rt rn)
        | rt == A32.pc && size /= A32.Word -> if hinted then Hint cond else unadmitted
        | rt == A32.sp && size /= A32.Word -> unadmitted
        | rn == A32.pc -> Load cond size False rt rn (A32.OffsetImmediate (direction (testBit first 7) (field second 11 0))) A32.OffsetOnly
        | otherwise -> address' (Load cond size False rt rn)
    hinted = rn == A32.pc || testBit first 7 || field second 11 6 == 0 || field second 11 8 == 12
    address' form
      | testBit first 7 = form (A32.OffsetImmediate (fromIntegral (field second 11 0))) A32.OffsetOnly
      | testBit second 11 =
          if not (testBit second 10) && not (testBit second 8)
            then unadmitted
            else form (A32.OffsetImmediate (direction (testBit second 9) (field second 7 0))) (indexed (testBit second 10) (testBit second 8))
      | field second 11 6 == 0 = form (A32.OffsetRegister True rm A32.LSL (fromIntegral (field second 5 4))) A32.OffsetOnly
      | otherwise = unadmitted
    s = field first 10 10
    j1 = field second 13 13
    j2 = field second 11 11
    far from low = displaced from 25
      (s `shiftL` 24 .|. nxor j1 `shiftL` 23 .|. nxor j2 `shiftL` 22 .|. field first 9 0 `shiftL` 12 .|. low)
    nxor bit = complement (bit `xor` s) .&. 1
    control = case (testBit second 14, testBit second 12) of
      (True, True) -> Branch cond True (far address (2 * field second 10 0))
      (True, False)
        | testBit second 0 -> unadmitted
        | otherwise -> Branch cond True (far (address .&. complement 2) (4 * field second 10 1))
      (False, True) -> Branch cond False (far address (2 * field second 10 0))
      (False, False)
        | field first 9 7 /= 7 ->
            if cond == always
              then Branch (Cond (field first 9 6)) False (displaced address 21
                (s `shiftL` 20 .|. j2 `shiftL` 19 .|. j1 `shiftL` 18 .|. field first 5 0 `shiftL` 12 .|. 2 * field second 10 0))
              else unadmitted
        | first .&. 0xffe0 == 0xf380 -> Rejected A32.SystemRegister
        | first == 0xf3af -> if field second 10 8 == 0 then (if field second 7 0 <= 1 then Hint cond else Rejected A32.WaitForEvent) else Rejected A32.InterruptMask
        | first == 0xf3bf -> Rejected A32.Barrier
        | first == 0xf3de -> Rejected A32.ExceptionReturn
        | first .&. 0xffef == 0xf3ef -> if rd `elem` [A32.sp, A32.pc] then unadmitted else ReadStatus cond rd
        | first .&. 0xfff0 == 0xf7f0 -> Rejected A32.UndefinedEncoding
        | otherwise -> unadmitted
