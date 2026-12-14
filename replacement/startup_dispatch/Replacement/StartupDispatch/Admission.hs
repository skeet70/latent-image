{-# LANGUAGE OverloadedStrings #-}
module Replacement.StartupDispatch.Admission
  ( AdmissionError (..), FrameProof, Phase (..), PathProof (..), Effect (..)
  , deriveFrameProof, proofPaths, scratchLow
  , Descriptor (..), TaskId (..), NameAddress (..), Priority (..), StackBytes (..), EntryAddress (..), Argument (..)
  , CallBoundary, callBoundaries, callPhase, callInstruction, callContinuation, callEffect, callStack, callLiveWords
  , StackOffset, stackOffsetValue, InstructionAddress, instructionAddressValue
  , clearInterval
  , SdGeometry (..), SdProof, deriveSdProof, sdProofValue, checkSdMutants
  ) where

import qualified A32 as A
import qualified Data.Aeson as J
import Data.Aeson ((.=))
import Control.Monad (foldM, unless)
import Data.Bits (complement, rotateR, shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (nub, sortOn)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Fixed

data AdmissionError = CarrierRejected | AdmissionError String deriving (Eq, Show)
data Phase = Setup | Root | Diagnostic | Idle0 | Idle1AndStandby | Other deriving (Eq, Show)
newtype TaskId = TaskId Word32 deriving (Eq, Show)
newtype NameAddress = NameAddress Word32 deriving (Eq, Show)
newtype Priority = Priority Word32 deriving (Eq, Show)
newtype StackBytes = StackBytes Word32 deriving (Eq, Show)
newtype EntryAddress = EntryAddress Word32 deriving (Eq, Show)
newtype Argument = Argument Word32 deriving (Eq, Show)
data Descriptor = Descriptor TaskId NameAddress Priority StackBytes EntryAddress Argument deriving (Eq, Show)
data Effect = ModeRead | ClearWords | Install | Submit Descriptor deriving (Eq, Show)
data PathProof = PathProof Phase [Effect] Bool deriving (Eq, Show)
newtype StackOffset = StackOffset Int deriving (Eq, Ord, Show)
newtype InstructionAddress = InstructionAddress Word32 deriving (Eq, Ord, Show)
data CallBoundary = CallBoundary
  { callPhase :: Phase, callInstruction :: InstructionAddress, callContinuation :: Maybe InstructionAddress
  , callEffect :: Effect, callStack :: StackOffset, callLiveWords :: [StackOffset]
  } deriving (Eq, Show)
data FrameProof = FrameProof Int [PathProof] [CallBoundary]

data Scalar = Constant Word32 | Interval Word32 Word32 | Stack Int | Incoming A.Reg
  | ReturnAddress | CodeAddress Word32 | CounterSample Word32 | SubmitResult TaskId | Unknown deriving (Eq, Show)
data Flags = Flags (Maybe Bool) (Maybe Bool) (Maybe Bool) (Maybe Bool)
data SdGeometry = SdGeometry Word32 Word32 Word32 Word32 deriving (Eq, Show)
data Lane = Primary | Secondary deriving (Eq, Show)
data SdCase = SdCase Lane Word32 Word32
data Carrier = Canonical | OnSd SdGeometry
data Action = ReadCount Word32 | Publish Word32 Scalar | ReleaseOrder Word32 | EnterRetained Effect
  deriving (Eq, Show)
data Event = Event Word32 Scalar Scalar deriving (Eq, Show)
data Expectation = Record Event | Call Effect deriving (Eq, Show)
data SdProof = SdProof Int [CallBoundary] [Word32] [Word32]

data Machine = Machine
  { registers :: M.Map A.Reg Scalar, memory :: M.Map Int Scalar
  , flags :: Flags, effects :: [Effect], pending :: [(Int, Word32)], calls :: [CallBoundary]
 , sdMemory :: M.Map Word32 Scalar, actions :: [Action], entered :: [Word32]
  , low :: Int, steps :: Int
  }

-- | The phase-0 mode-1 word fill: [0x89ec00, 0xbf1a00), image 4's BSS
-- (reports/replacement-inventory-baseline.md:848).
clearStart, clearEnd :: Word32
clearStart = 0x89ec00
clearEnd = 0xbf1a00

clearInterval :: (Word32, Word32)
clearInterval = (clearStart, clearEnd)

proofPaths :: FrameProof -> [PathProof]
proofPaths (FrameProof _ paths _) = paths

scratchLow :: FrameProof -> Int
scratchLow (FrameProof bottom _ _) = bottom

callBoundaries :: FrameProof -> [CallBoundary]
callBoundaries (FrameProof _ _ boundaries) = boundaries

stackOffsetValue :: StackOffset -> Int
stackOffsetValue (StackOffset offset) = offset

instructionAddressValue :: InstructionAddress -> Word32
instructionAddressValue (InstructionAddress address) = address

descriptor :: [Word32] -> Either AdmissionError Descriptor
descriptor [task,name,priority,stack,code,argument] =
  Right (Descriptor (TaskId task) (NameAddress name) (Priority priority) (StackBytes stack) (EntryAddress code) (Argument argument))
descriptor _ = Left (AdmissionError "A32 descriptor does not contain six assigned words")

require :: Bool -> String -> Either AdmissionError ()
require premise message = unless premise (Left (AdmissionError message))

known :: Scalar -> Either AdmissionError Word32
known (Constant word) = Right word
known _ = Left (AdmissionError "A32 operand is not a proven constant")

get :: Machine -> A.Reg -> Scalar
get machine register = M.findWithDefault Unknown register (registers machine)

-- Deallocated words lose stored-value and saved-return provenance.
put :: A.Reg -> Scalar -> Machine -> Either AdmissionError Machine
put register value machine = case (register,value) of
  (A.Reg 13,Stack offset) -> do
    require (offset >= -4096 && offset <= 0 && offset .&. 3 == 0)
      "A32 SP is misaligned or outside the admitted stack"
    pure machine
      { registers = M.insert register value (registers machine)
      , memory = M.filterWithKey (\address _ -> address >= offset) (memory machine)
      , pending = filter ((>= offset) . fst) (pending machine)
      , low = min (low machine) offset
      }
  (A.Reg 13,_) -> Left (AdmissionError "A32 SP loses incoming-stack provenance")
  _ -> pure machine {registers = M.insert register value (registers machine)}

condition :: Flags -> A.Cond -> Either AdmissionError Bool
condition (Flags n z c v) (A.Cond code) = case code of
  14 -> Right True
  0 -> need z
  1 -> not <$> need z
  2 -> need c
  3 -> not <$> need c
  8 -> (&&) <$> need c <*> (not <$> need z)
  9 -> (||) <$> (not <$> need c) <*> need z
  10 -> (==) <$> need n <*> need v
  11 -> (/=) <$> need n <*> need v
  12 -> (&&) <$> (not <$> need z) <*> ((==) <$> need n <*> need v)
  13 -> (||) <$> need z <*> ((/=) <$> need n <*> need v)
  _ -> Left (AdmissionError "A32 condition is outside admission")
  where need = maybe (Left (AdmissionError "A32 condition depends on an unproved flag")) Right

bounds :: Scalar -> Maybe (Word32, Word32)
bounds (Constant word) = Just (word, word)
bounds (Interval first lastWord) = Just (first, lastWord)
bounds _ = Nothing

compareFlags :: Scalar -> Scalar -> Either AdmissionError Flags
compareFlags left right = case (bounds left, bounds right) of
  (Just (a,b), Just (c,d)) | a == b && c == d ->
    let result = a - c
        negative word = word .&. 0x80000000 /= 0
    in Right (Flags (Just (negative result)) (Just (a == c)) (Just (a >= c))
      (Just (negative a /= negative c && negative result /= negative a)))
  (Just (a,b), Just (c,d)) | b < c || a > d ->
    Right (Flags Nothing (Just False) (Just (a > d)) Nothing)
  _ -> Left (AdmissionError "A32 comparison does not separate the entire input class")

operand :: Machine -> A.Operand -> Either AdmissionError Scalar
operand _ (A.Immediate word) = Right (Constant word)
operand machine (A.ShiftedImmediate register A.LSL 0) = Right (get machine register)
operand machine (A.ShiftedImmediate register shift amount) | amount > 0 && amount < 32 = do
  word <- known (get machine register)
  case shift of
    A.LSL -> Right (Constant (word `shiftL` amount))
    A.LSR -> Right (Constant (word `shiftR` amount))
    _ -> Left (AdmissionError "A32 shift is outside admission")
operand _ _ = Left (AdmissionError "A32 register shift is outside admission")
extendScalar :: Int -> A.ZeroExtension -> Scalar -> Either AdmissionError Scalar
extendScalar rotation extension value = do
  require (rotation `elem` [0,8,16,24])
    "A32 zero extension has an unsupported rotation"
  let mask = A.zeroExtendValue extension maxBound
  case value of
    Constant word -> pure (Constant (A.zeroExtendValue extension (rotateR word rotation)))
    Interval _ lastWord | rotation == 0 && lastWord <= mask -> pure value
    Interval _ _ -> pure (Interval 0 mask)
    Unknown -> pure (Interval 0 mask)
    _ -> Left (AdmissionError "A32 zero extension loses capability provenance")


arithmetic :: A.DataOp -> Scalar -> Scalar -> Either AdmissionError Scalar
arithmetic A.MOV _ right = Right right
arithmetic A.ADD (Stack offset) (Constant word) = Right (Stack (offset + fromIntegral word))
arithmetic A.SUB (Stack offset) (Constant word) = Right (Stack (offset - fromIntegral word))
arithmetic operation (Constant left) (Constant right) = Constant <$> case operation of
  A.ADD -> Right (left + right)
  A.SUB -> Right (left - right)
  A.RSB -> Right (right - left)
  A.AND -> Right (left .&. right)
  A.ORR -> Right (left .|. right)
  A.BIC -> Right (left .&. complement right)
  _ -> Left (AdmissionError "A32 arithmetic is outside admission")
arithmetic A.SUB (Interval first lastWord) (Constant word) | first >= word = Right (Interval (first-word) (lastWord-word))
arithmetic _ _ _ = Left (AdmissionError "A32 arithmetic loses a symbolic premise")

allocatedWord :: Int -> Machine -> Either AdmissionError ()
allocatedWord address machine = do
  case get machine A.sp of
    Stack offset -> require (offset >= -4096 && offset <= 0 && offset .&. 3 == 0 && address >= offset)
      "A32 word access leaves the allocated stack"
    _ -> Left (AdmissionError "A32 word access has no proven SP")
  require (address .&. 3 == 0 && address < 0 && address /= -20)
    "A32 word access touches the unknown word or leaves the admitted stack"

writeStack :: Int -> Scalar -> Machine -> Either AdmissionError Machine
writeStack address value machine = do
  allocatedWord address machine
  writes <- if address `elem` [-44,-40,-36,-32,-28,-24] then do
    word <- known value
    pure (pending machine ++ [(address,word)])
    else pure (pending machine)
  pure machine {memory = M.insert address value (memory machine), pending = writes, low = min (low machine) address}

readStack :: Int -> Machine -> Either AdmissionError Scalar
readStack address machine = do
  allocatedWord address machine
  maybe (Left (AdmissionError "A32 reads an uninitialized or alias-visible frame word")) Right (M.lookup address (memory machine))

entry :: Word32
entry = 0x69cdf8

deriveFrameProof :: B.ByteString -> Either AdmissionError FrameProof
deriveFrameProof bytes = do
  unless (not (B.null bytes) && B.length bytes <= 396 && B.length bytes `mod` 4 == 0) (Left CarrierRejected)
  paths <- sequence [derivePath Canonical bytes Nothing M.empty phase mode status | phase <- [Setup,Root,Diagnostic,Idle0,Idle1AndStandby,Other]
    , mode <- if phase == Setup then [Constant 0,Constant 1,Interval 2 maxBound] else [Unknown]
    , status <- if phase == Setup then [Constant 0,Interval 1 maxBound] else [Unknown]]
  pure (FrameProof (minimum (map (low . fst) paths)) (map snd paths)
    (concatMap (calls . fst) paths))

derivePath :: Carrier -> B.ByteString -> Maybe SdCase -> M.Map Word32 Scalar
  -> Phase -> Scalar -> Scalar -> Either AdmissionError (Machine, PathProof)
derivePath carrier bytes context preload = run
  where
    (start, end, clamp) = case carrier of
      Canonical -> (entry, entry + fromIntegral (B.length bytes), clearEnd)
      OnSd (SdGeometry first lastCode _ _) -> (first, lastCode, Fixed.imageBase)
    isSd = case carrier of Canonical -> False; OnSd _ -> True
    fromContext = concrete context
    inside pc = pc >= start && pc + 4 <= end && pc .&. 3 == 0
    loadExternal pc address machine = case carrier of
      OnSd geometry
        | address == 0xfff91000 ->
            pure (CounterSample pc,machine {actions = ReadCount pc : actions machine})
        | any (\lane -> let (base,_) = laneLocation geometry lane in address == base || address == base + 4) [Primary, Secondary] ->
            pure (M.findWithDefault (Constant 0) address (sdMemory machine),machine)
      _ -> Left (AdmissionError ("unadmitted nonstack load at " ++ show pc ++ " from " ++ show address))
    storeExternal pc address value machine = case carrier of
      OnSd geometry
        | address .&. 3 == 0 && any (inLane geometry address) [Primary,Secondary] ->
            pure machine
              { sdMemory = M.insert address (fromContext value) (sdMemory machine)
              , actions = Publish address (fromContext value) : actions machine }
      _ -> Left (AdmissionError ("unadmitted nonstack store at " ++ show pc ++ " to " ++ show address))
    inLane geometry address lane =
      let (base, count) = laneLocation geometry lane in address >= base && address < base + 32 * (1 + count)
    addFlags left right = do
      a <- known left
      b <- known right
      let result = a + b
          negative word = word .&. 0x80000000 /= 0
      pure (Flags (Just (negative result)) (Just (result == 0)) (Just (result < a))
        (Just (negative a == negative b && negative result /= negative a)))
    instruction pc = do
      require (inside pc) "A32 execution leaves its linked carrier"
      pure (A.decode pc (U.word32At bytes (fromIntegral (pc-start))))
    run phase mode status = do
      let input = case phase of
            Setup -> Constant 0; Root -> Constant 1; Diagnostic -> Constant 2
            Idle0 -> Constant 3; Idle1AndStandby -> Constant 4; Other -> Interval 5 maxBound
          initial = Machine (M.fromList ([(A.Reg n,Incoming (A.Reg n)) | n <- [0..12]]
              ++ [(A.sp,Stack 0),(A.lr,maybe ReturnAddress (CodeAddress . caseCaller) context)]))
            M.empty (Flags Nothing Nothing Nothing Nothing) [] [] [] preload [] [] 0 0
          expected = case phase of
            Setup -> [ModeRead] ++ [ClearWords | mode == Constant 1] ++ [Install]
            Root -> [Submit (Descriptor (TaskId 104) (NameAddress 0x781960) (Priority 1) (StackBytes 0x400) (EntryAddress 0x69d160) (Argument 0))]
            Diagnostic -> []
            Idle0 -> [Submit (Descriptor (TaskId 102) (NameAddress 0x781968) (Priority 15) (StackBytes 0x400) (EntryAddress 0x69cbf0) (Argument 0))]
            Idle1AndStandby ->
              [ Submit (Descriptor (TaskId 103) (NameAddress 0x781970) (Priority 15) (StackBytes 0x400) (EntryAddress 0x69cbf0) (Argument 0))
              , Submit (Descriptor (TaskId 93) (NameAddress 0x781978) (Priority 13) (StackBytes 0x400) (EntryAddress 0x69cd58) (Argument 0))
              ]
            Other -> []
          finish spins machine = do
            require (effects machine == expected && null (pending machine)) "A32 ordered effects differ from startup dispatch"
            require (spins == (phase == Setup && status /= Constant 0)) "A32 setup return/spin outcome differs"
            unless spins $ do
              require (get machine A.sp == Stack 0) "A32 return changes incoming SP"
              require (all (\n -> get machine (A.Reg n) == Incoming (A.Reg n)) [4..11]) "A32 return changes a caller-live register"
              require (get machine (A.Reg 0) == Constant (if phase == Diagnostic then 0x69cc6c else 0)) "A32 dispatch return differs"
            pure (machine,PathProof phase (effects machine) spins)
          retained at target machine = do
            offset <- case get machine A.sp of
              Stack value | value <= -48 -> Right value
              _ -> Left (AdmissionError "A32 retained call overlaps the guest frame")
            require (target == 0x725dd8 || null (pending machine)) "A32 descriptor writes precede an unrelated service"
            (effect, result) <- case target of
              0x657184 -> pure (ModeRead,mode)
              0x7221a0 -> do
                require (map (get machine . A.Reg) [0,1,2] == map Constant [clearStart,0,(clamp - clearStart) `div` 4]) "A32 clear interface differs"
                pure (ClearWords,Unknown)
              0x725a04 -> pure (Install,status)
              0x725dd8 -> do
                require (get machine (A.Reg 0) == Stack (-44)) "A32 descriptor moved from incoming SP - 44"
                require (map fst (pending machine) == [-44,-40,-36,-32,-28,-24]) "A32 descriptor stores are missing, repeated or reordered"
                submitted <- descriptor (map snd (pending machine))
                let Descriptor task _ _ _ _ _ = submitted
                pure (Submit submitted, if isSd then SubmitResult task else Unknown)
              _ -> Left (AdmissionError "A32 external call is not a retained startup service")
            let continuation = case get machine A.lr of CodeAddress address -> Just (InstructionAddress address); _ -> Nothing
                boundary = CallBoundary phase (InstructionAddress at) continuation effect
                  (StackOffset offset) (map StackOffset (M.keys (memory machine)))
            require (not isSd || (offset >= -64 && offset `mod` 8 == 0 && continuation /= Nothing))
              ("SD retained call violates S-64 or alignment: " ++ show boundary)
            clobbered <- foldM (\state register -> put register Unknown state) machine (map A.Reg [0,1,2,3,12] ++ [A.lr])
            changed <- put (A.Reg 0) result clobbered
            pure (changed
              { effects = effects machine ++ [effect], pending = [], flags = Flags Nothing Nothing Nothing Nothing
              , calls = calls machine ++ [boundary]
              , actions = if isSd then EnterRetained effect : actions machine else actions machine
              , memory = if target == 0x725dd8 then foldr M.delete (memory machine) [-44,-40,-36,-32,-28,-24] else memory machine
              })
          walk pc machine = do
            require (steps machine < 1024) "A32 path exceeds the finite admission bound"
            decoded <- instruction pc
            let advanced = machine
                  { steps = steps machine + 1, entered = if isSd then pc : entered machine else [] }
                next = walk (pc+4)
                assign register value = if register == A.pc then transfer value advanced else put register value advanced >>= next
                execute cond action = condition (flags machine) cond >>= \taken -> if taken then action else next advanced
                transfer ReturnAddress returned = finish False returned
                transfer (CodeAddress target) changed
                  | Just target == (caseCaller <$> context) = finish False changed
                  | otherwise = walk target changed
                transfer (Constant target) changed
                  | not isSd = walk target changed
                transfer _ _ = Left (AdmissionError "A32 indirect transfer has unknown provenance")
                shiftedAddress base displacement = case (get machine base,displacement) of
                  (Stack root,A.OffsetImmediate delta) -> pure (Stack (root + fromIntegral delta))
                  (value,A.OffsetImmediate delta) | isSd -> arithmetic A.ADD value (Constant (fromIntegral delta))
                  _ -> Left (AdmissionError "A32 indexed address has unproved displacement")
                allocatedAt base address indexing = case indexing of
                  A.PreIndexed | base == A.sp -> put base address advanced
                  _ -> pure advanced
                fetch address allocated = case address of
                  Stack at -> (,allocated) <$> readStack at allocated
                  Constant at | isSd -> loadExternal pc at allocated
                  _ -> Left (AdmissionError "A32 load has unknown address")
                store address allocated value = case address of
                  Stack at -> writeStack at value allocated
                  Constant at | isSd -> storeExternal pc at value allocated
                  _ -> Left (AdmissionError "A32 store has unknown address")
            case decoded of
              A.MoveWide cond destination word -> execute cond (assign destination (Constant word))
              A.MoveTop cond destination word -> execute cond $ do
                previous <- known (get machine destination)
                assign destination (Constant ((previous .&. 0xffff) .|. (word `shiftL` 16)))
              A.ZeroExtend cond destination source rotation extension -> execute cond $ do
                require (destination /= A.sp && destination /= A.pc && source /= A.pc)
                  "A32 zero extension cannot use SP or PC as a destination or PC as a source"
                value <- extendScalar rotation extension (get machine source)
                assign destination value
              A.DataProcessing cond operation updates destination source value -> execute cond $ do
                right <- operand machine value
                if operation == A.CMP && updates then do
                  compared <- compareFlags (fromContext (get machine source)) (fromContext right)
                  next advanced {flags = compared}
                else if isSd && operation == A.ADD && updates then do
                  let left = get machine source
                  updatedFlags <- addFlags (fromContext left) (fromContext right)
                  result <- arithmetic operation left right
                  updated <- put destination result advanced {flags = updatedFlags}
                  next updated
                else do
                  require (not updates) "A32 arithmetic flag update is not admitted"
                  result <- case operation of
                    A.MVN | isSd -> Constant . complement <$> known right
                    A.EOR | isSd -> Constant <$> (xor <$> known (get machine source) <*> known right)
                    _ -> arithmetic operation (get machine source) right
                  assign destination result
              A.Store cond A.Word source base displacement indexing -> execute cond $ do
                require (indexing == A.OffsetOnly || base /= source) "A32 store writeback overlaps its source"
                address <- shiftedAddress base displacement
                let actual = if indexing == A.PostIndexed then get machine base else address
                allocated <- allocatedAt base address indexing
                changed <- store actual allocated (get machine source)
                updated <- if indexing == A.OffsetOnly then pure changed else put base address changed
                next updated
              A.Load cond A.Word False destination base displacement indexing -> execute cond $ do
                require (indexing == A.OffsetOnly || base /= destination) "A32 load writeback overlaps its destination"
                if base == A.pc && indexing == A.OffsetOnly then case displacement of
                  A.OffsetImmediate delta -> do
                    let address = toInteger pc + 8 + toInteger delta
                    require (address >= toInteger start && address + 4 <= toInteger start + toInteger (B.length bytes) && address `mod` 4 == 0) "A32 literal leaves carrier"
                    assign destination (Constant (U.word32At bytes (fromIntegral (address-toInteger start))))
                  _ -> Left (AdmissionError "A32 literal address is not immediate")
                else do
                  address <- shiftedAddress base displacement
                  let actual = if indexing == A.PostIndexed then get machine base else address
                  allocated <- allocatedAt base address indexing
                  (value, fetched) <- fetch actual allocated
                  changed <- if indexing == A.OffsetOnly then pure fetched else put base address fetched
                  if destination == A.pc then transfer value changed else put destination value changed >>= next
              A.StoreMultiple cond base A.DecrementBefore True saved -> execute cond $ do
                root <- case get machine base of Stack address -> Right address; _ -> Left (AdmissionError "A32 push has unknown base")
                require (base == A.sp && not (null saved) && base `notElem` saved && A.pc `notElem` saved)
                  "A32 block store has an unsupported base or register list"
                let bottom = root - 4 * length saved
                allocated <- put A.sp (Stack bottom) advanced
                changed <- foldM (\state (address,register) -> writeStack address (get machine register) state) allocated (zip [bottom,bottom+4..] saved)
                next changed
              A.LoadMultiple cond base A.IncrementAfter True restored -> execute cond $ do
                root <- case get machine base of Stack address -> Right address; _ -> Left (AdmissionError "A32 pop has unknown base")
                require (base == A.sp && not (null restored) && base `notElem` restored)
                  "A32 block load has an unsupported base or register list"
                values <- mapM (`readStack` machine) (take (length restored) [root,root+4..])
                loaded <- foldM (\state (register,value) -> put register value state) advanced (zip restored values)
                changed <- put A.sp (Stack (root+4*length restored)) loaded
                if A.pc `elem` restored then transfer (get changed A.pc) changed else next changed
              A.Branch cond link target -> execute cond $ do
                if link then do
                  require (not isSd || case get machine A.sp of Stack offset -> offset `mod` 8 == 0; _ -> False)
                    "SD call stack is not eight-byte aligned"
                  called <- put A.lr (CodeAddress (pc+4)) advanced
                  if inside target then walk target called
                  else retained pc target called >>= next
                else if target == pc then finish True advanced
                else if inside target then walk target advanced
                else retained pc target advanced >>= transfer (get advanced A.lr)
              A.BranchExchange cond link register -> execute cond $ do
                require (not link) "A32 computed call is not admitted"
                transfer (get machine register) advanced
              A.Hint cond | U.word32At bytes (fromIntegral (pc-start)) == 0xe320f000 -> execute cond (next advanced)
              A.Rejected A.Barrier | isSd && U.word32At bytes (fromIntegral (pc-start)) == 0xf57ff05f ->
                next advanced {actions = ReleaseOrder pc : actions machine}
              _ -> Left (AdmissionError ("A32 instruction is outside startup admission: " ++ show decoded))
      started <- put (A.Reg 0) input initial
      result@(machine,_) <- walk start started
      require (low machine <= -48) "A32 adapter does not establish the original guest frame"
      require (not isSd || low machine >= -72)
        ("SD owned frame exceeds S-72: " ++ show (low machine, calls machine))
      pure result

concrete :: Maybe SdCase -> Scalar -> Scalar
concrete (Just (SdCase _ sp _)) (Stack offset) = Constant (sp + fromIntegral offset)
concrete (Just _) (CodeAddress address) = Constant address
concrete _ value = value

laneLocation :: SdGeometry -> Lane -> (Word32, Word32)
laneLocation (SdGeometry _ _ primary _) Primary = (primary .|. 0x40000000, 18)
laneLocation (SdGeometry _ _ _ secondary) Secondary = (secondary .|. 0x40000000, 8)

sdOffset :: Word32 -> Int
sdOffset address = fromIntegral (address - Fixed.imageBase - Fixed.headerBytes)

sdGeometryValid :: SdGeometry -> B.ByteString -> Bool
sdGeometryValid (SdGeometry start codeEnd primary secondary) bytes =
  let first = Fixed.imageBase + Fixed.headerBytes
      end = toInteger first + toInteger (B.length bytes)
  in start == first && codeEnd > start && codeEnd .&. 3 == 0
    && end <= toInteger Fixed.imageLimit && codeEnd <= primary && primary .&. 31 == 0
    && toInteger primary + 608 <= toInteger secondary && secondary .&. 31 == 0
    && toInteger secondary + 288 == end
    && B.all (== 0) (B.take 608 (B.drop (sdOffset primary) bytes))
    && B.all (== 0) (B.drop (sdOffset secondary) bytes)

phaseWord :: Phase -> Word32
phaseWord phase = case phase of
  Setup -> 0; Root -> 1; Diagnostic -> 2; Idle0 -> 3; Idle1AndStandby -> 4; Other -> 5

sdCase :: Lane -> Phase -> SdCase
sdCase Primary phase = SdCase Primary 0x40063450 $ case phase of
  Setup -> 0x40a00; Root -> 0x40a38; Idle0 -> 0x40a40; Diagnostic -> 0x40a6c; _ -> 0x40a00
sdCase Secondary phase = SdCase Secondary 0x400f3410 $
  if phase == Diagnostic then 0xd0a6c else 0xd0af0

caseCaller :: SdCase -> Word32
caseCaller (SdCase _ _ lr) = lr

transcript :: SdCase -> Phase -> Scalar -> Scalar -> [Effect] -> [Expectation]
transcript (SdCase _ sp lr) phase mode status serviceEffects =
  event 1 (Constant lr) zero : concatMap service serviceEffects ++ ending
  where
    zero = Constant 0
    event kind = (Record .) . Event (phaseWord phase * 256 + kind)
    service effect = case effect of
      ModeRead -> [event 3 zero zero, Call effect, event 4 mode zero]
      ClearWords -> [event 5 (Constant clearStart) (Constant ((Fixed.imageBase - clearStart) `div` 4)),
        Call effect, event 6 zero zero]
      Install -> [event 7 zero zero, Call effect, event 8 status zero]
      Submit (Descriptor tid@(TaskId task) _ _ _ _ _) ->
        [event 10 (Constant task) (Constant (sp - 44)), Call effect, event 11 (Constant task) (SubmitResult tid)]
    ending
      | phase == Setup && status /= zero = [event 9 (Constant 1) zero]
      | otherwise = [event 2 (Constant (if phase == Diagnostic then 0x69cc6c else 0)) zero]

checkTranscript :: Word32 -> Word32 -> [Expectation] -> [Action] -> Either AdmissionError ()
checkTranscript base = go
  where
    go _ [] [] = pure ()
    go seqNo (Call expected : rest) (EnterRetained actual : remaining)
      | expected == actual = go seqNo rest remaining
    go seqNo (Record (Event tag a b) : rest) (ReadCount site : remaining) = do
      let next = seqNo + 1
          row = base + 32 * next
          payload = [Publish (row + 4) (Constant tag), Publish (row + 8) (CounterSample site),
            Publish (row + 12) a, Publish (row + 16) b]
          address action = case action of Publish at _ -> at; _ -> 0
      case splitAt 4 remaining of
        (writes, ReleaseOrder _ : Publish at committed : ReleaseOrder _ : Publish header count : suffix)
          | sortOn address writes == payload && at == row && header == base
          && committed == Constant next && count == Constant next -> go next rest suffix
        _ -> mismatch (take 8 remaining)
    go _ _ actual = mismatch (take 9 actual)
    mismatch actual = Left (AdmissionError ("SD committed transcript differs: " ++ show actual))

deriveSdProof :: SdGeometry -> B.ByteString -> Either AdmissionError SdProof
deriveSdProof geometry bytes = do
  unless (sdGeometryValid geometry bytes) (Left CarrierRejected)
  primary <- concat <$> sequence
    [ boot Primary (if result == zero then [Setup,Root,Idle0,Diagnostic] else [Setup]) mode result
    | mode <- [zero,Constant 1,Interval 2 maxBound], result <- [zero,Interval 1 maxBound] ]
  peer <- boot Secondary [Idle1AndStandby,Diagnostic] Unknown Unknown
  exclusions <- sequence
    [ excluded (SdCase lane sp lr) phase
    | (lane, sp, lr, phase) <-
      [ (Primary,0x40063458,0x40a6c,Diagnostic), (Primary,0x40063450,0x40a68,Diagnostic)
      , (Primary,0x40063450,0xd0a6c,Diagnostic), (Secondary,0x400f3410,0x40a40,Idle0)
      , (Secondary,0x400f3410,0xd0a6c,Other) ] ]
  full <- sequence [overflow lane loss | lane <- [Primary,Secondary], loss <- [0,maxBound]]
  let machines = primary ++ peer ++ exclusions ++ full
      samples = nub [pc | machine <- machines, ReadCount pc <- actions machine]
      sites = nub (concatMap entered machines)
  require (length samples == 1) "SD emitter does not use a single timer load site"
  pure (SdProof (minimum (map low machines)) (nub (concatMap calls machines)) samples sites)
  where
    zero = Constant 0
    carrier = OnSd geometry
    boot lane phases mode status = reverse . snd <$> foldM next (M.empty,[]) phases
      where
        (base, capacity) = laneLocation geometry lane
        next (memoryBefore, machines) phase = do
          count <- known (M.findWithDefault zero base memoryBefore)
          let context = sdCase lane phase
          (machine, PathProof _ serviceEffects _) <- derivePath carrier bytes (Just context) memoryBefore phase mode status
          let wanted = transcript context phase mode status serviceEffects
              used = count + fromIntegral (length [() | Record _ <- wanted])
          require (used <= capacity) "SD natural transcript exceeds its lane"
          checkTranscript base count wanted (reverse (actions machine))
          pure (sdMemory machine,machine : machines)
    excluded context phase = do
      (machine, PathProof _ serviceEffects _) <- derivePath carrier bytes (Just context) M.empty phase Unknown Unknown
      require (reverse (actions machine) == map EnterRetained serviceEffects) "SD foreign caller context records an event"
      pure machine
    overflow lane loss = do
      let (base,capacity) = laneLocation geometry lane
          state = M.fromList [(base,Constant capacity),(base + 4,Constant loss),(base + 32,Constant 1)]
          writes = if loss == maxBound then [] else [Publish (base + 4) (Constant 1), Publish (base + 4) (Constant 2)]
      (machine,_) <- derivePath carrier bytes (Just (sdCase lane Diagnostic)) state Diagnostic Unknown Unknown
      require (reverse (actions machine) == writes) "SD loss handling samples the timer, wraps or rewrites an existing row"
      pure machine

sdProofValue :: SdProof -> J.Value
sdProofValue (SdProof bottom boundaries samples _) = J.object
  [ "owned_low_from_caller_sp" .= bottom
  , "retained_calls" .= map callValue boundaries
  , "raw_mmio_reads" .= [J.object ["pc" .= pc,"address" .= (0xfff91000 :: Word32),"bytes" .= (4 :: Int)] | pc <- samples]
  , "raw_mmio_writes" .= ([] :: [Word32])
  , "clear_words" .= ((Fixed.imageBase - clearStart) `div` 4)
  , "clear_interval" .= [clearStart,Fixed.imageBase]
  ]
  where
    callValue boundary = J.object
      [ "phase" .= phaseWord (callPhase boundary)
      , "effect" .= show (callEffect boundary)
      , "instruction" .= instructionAddressValue (callInstruction boundary)
      , "retained_sp_from_caller_sp" .= stackOffsetValue (callStack boundary)
      , "live_words_from_caller_sp" .= map stackOffsetValue (callLiveWords boundary)
      ]

checkSdMutants :: SdGeometry -> B.ByteString -> Either AdmissionError [String]
checkSdMutants geometry bytes = do
  SdProof _ boundaries samples sites <- deriveSdProof geometry bytes
  let word pc = U.word32At bytes (sdOffset pc)
      mutate pc replacement = B.take (sdOffset pc) bytes <> U.putWord32 replacement <> B.drop (sdOffset pc + 4) bytes
      refuses pc replacement = case deriveSdProof geometry (mutate pc replacement) of Left _ -> True; Right _ -> False
      clearSites = nub [instructionAddressValue (callInstruction b) | b <- boundaries, callEffect b == ClearWords]
      clearChanged pc = case (A.decode pc (word pc), deriveSdProof geometry (mutate pc (word pc `xor` 1))) of
        (A.MoveWide _ _ _, Left (AdmissionError "A32 clear interface differs")) -> True
        (A.MoveTop _ _ _, Left (AdmissionError "A32 clear interface differs")) -> True
        _ -> False
      touchesSeventhWord pc = case A.decode pc (word pc) of
        A.Store _ A.Word _ _ (A.OffsetImmediate 20) A.OffsetOnly ->
          case deriveSdProof geometry (mutate pc (word pc `xor` 12)) of
            Left (AdmissionError "A32 word access touches the unknown word or leaves the admitted stack") -> True
            _ -> False
        _ -> False
  require (any (\pc -> any (\site -> site <= pc && pc - site <= 48 && clearChanged site) sites) clearSites)
    "SD wrong live clear control did not reach the independently checked clear call"
  require (any (\site -> refuses site (word site `xor` 4)) samples) "SD alternate device read control passed"
  require (any (\site -> word site == 0xf57ff05f && refuses site 0xe320f000) sites) "SD lost release barrier control passed"
  require (any touchesSeventhWord sites) "SD seventh-descriptor-word control passed"
  pure ["wrong-live-clear", "different-counter-address", "missing-release-barrier", "seventh-descriptor-word"]
