{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE PatternSynonyms #-}
-- | Checked parsing of the native runner's output.
--
-- The parser owns the wire-independent checks shared by every consumer:
-- status/exit/engine consistency, the register set, region order and sizes,
-- and the provenance log's retention state. A @Truncated@ provenance is not a
-- complete effect proof. It does not decide what a case means.
module Emulation.NativeObservation
  ( RegionId (..)
  , GuestAddress (..)
  , Register (..)
  , registerLabel
  , registerFromLabel
  , registerLabels
  , RunnerStatus (..)
  , runnerStatusFromLabel
  , runnerStatusLabel
  , InstructionCount (..)
  , EngineError (..)
  , ProvenanceTotal (..)
  , WriteBytes (..)
  , Write (..)
  , Provenance (..)
  , provenanceWrites
  , provenanceCount
  , Barrier (..)
  , SystemRegister (..)
  , Maintenance (..)
  , WriteValue (..)
  , Ordered (OrderedWrite, OrderedDeviceRead, OrderedBarrier, OrderedSystemWrite, OrderedMaintenance)
  , barrierPc
  , KernelObservation (..)
  , Coverage (..)
  , NativeObservation (..)
  , lookupRegister
  , ObservationError (..)
  , observeNative
  , evaluateObservation
  , reportRunnerExit
  , renderObservationError
  , regionIdOf
  , regionBounds
  , regionInitialBytes
  , parseWord32
  , hexWord32
  ) where

import Control.Exception (evaluate)
import Control.Monad (forM, when)
import Data.Aeson (Value (..))
import qualified Data.ByteString as B
import Data.Char (isHexDigit)
import qualified Data.Map.Strict as M
import Data.Scientific (floatingOrInteger)
import Data.Word (Word32, Word64, Word8)
import Emulation.NativeCase (Region (..))
import FujiAF.Host (get, keys, list, str)
import Numeric (readHex, showHex)
import System.Exit (ExitCode (..))

-- | The region identifier from the case description.
newtype RegionId = RegionId {regionName :: String}
  deriving (Eq, Ord, Show)

-- | A 32-bit guest address, widened for arithmetic.
newtype GuestAddress = GuestAddress {guestAddress :: Word64}
  deriving (Eq, Ord, Show)

data Register
  = R0 | R1 | R2 | R3 | R4 | R5 | R6 | R7 | R8 | R9 | R10 | R11 | R12
  | Sp | Lr | Cpsr | Pc
  deriving (Bounded, Enum, Eq, Ord, Show)

registerLabels :: [Register]
registerLabels = [minBound .. maxBound]

registerLabel :: Register -> String
registerLabel R0 = "r0"
registerLabel R1 = "r1"
registerLabel R2 = "r2"
registerLabel R3 = "r3"
registerLabel R4 = "r4"
registerLabel R5 = "r5"
registerLabel R6 = "r6"
registerLabel R7 = "r7"
registerLabel R8 = "r8"
registerLabel R9 = "r9"
registerLabel R10 = "r10"
registerLabel R11 = "r11"
registerLabel R12 = "r12"
registerLabel Sp = "sp"
registerLabel Lr = "lr"
registerLabel Cpsr = "cpsr"
registerLabel Pc = "pc"

registerFromLabel :: String -> Maybe Register
registerFromLabel text =
  case [register | register <- registerLabels, registerLabel register == text] of
    (register : _) -> Just register
    [] -> Nothing

data RunnerStatus
  = Returned
  | InstructionBudget
  | WallBudget
  | MemoryGuard
  | FetchGuard
  | UnknownCall
  | UnsupportedInstruction
  | StubContract
  | StopAddress
  | RunnerEngineError
  | InvalidCase
  | HostTimeout
  | RunnerFailure
  | InvalidOutput
  | OtherStatus String
  deriving (Eq, Show)

runnerStatusFromLabel :: String -> RunnerStatus
runnerStatusFromLabel "returned" = Returned
runnerStatusFromLabel "instruction_budget" = InstructionBudget
runnerStatusFromLabel "wall_budget" = WallBudget
runnerStatusFromLabel "memory_guard" = MemoryGuard
runnerStatusFromLabel "fetch_guard" = FetchGuard
runnerStatusFromLabel "unknown_call" = UnknownCall
runnerStatusFromLabel "unsupported_instruction" = UnsupportedInstruction
runnerStatusFromLabel "stub_contract" = StubContract
runnerStatusFromLabel "stop_address" = StopAddress
runnerStatusFromLabel "engine_error" = RunnerEngineError
runnerStatusFromLabel "invalid_case" = InvalidCase
runnerStatusFromLabel "host_timeout" = HostTimeout
runnerStatusFromLabel "runner_failure" = RunnerFailure
runnerStatusFromLabel "invalid_output" = InvalidOutput
runnerStatusFromLabel other = OtherStatus other

runnerStatusLabel :: RunnerStatus -> String
runnerStatusLabel Returned = "returned"
runnerStatusLabel InstructionBudget = "instruction_budget"
runnerStatusLabel WallBudget = "wall_budget"
runnerStatusLabel MemoryGuard = "memory_guard"
runnerStatusLabel FetchGuard = "fetch_guard"
runnerStatusLabel UnknownCall = "unknown_call"
runnerStatusLabel UnsupportedInstruction = "unsupported_instruction"
runnerStatusLabel StubContract = "stub_contract"
runnerStatusLabel StopAddress = "stop_address"
runnerStatusLabel RunnerEngineError = "engine_error"
runnerStatusLabel InvalidCase = "invalid_case"
runnerStatusLabel HostTimeout = "host_timeout"
runnerStatusLabel RunnerFailure = "runner_failure"
runnerStatusLabel InvalidOutput = "invalid_output"
runnerStatusLabel (OtherStatus other) = other

newtype InstructionCount = InstructionCount {instructionCount :: Word64}
  deriving (Eq, Show)

newtype EngineError = EngineError {engineError :: Word32}
  deriving (Eq, Show)

newtype ProvenanceTotal = ProvenanceTotal {provenanceTotal :: Word64}
  deriving (Eq, Show)

newtype WriteBytes = WriteBytes {writeBytes :: Word8}
  deriving (Eq, Show)

data Write = Write
  { writeAddress :: GuestAddress
  , writeLength :: WriteBytes
  }
  deriving (Eq, Show)

data Provenance
  = Complete ProvenanceTotal [Write]
  | Truncated ProvenanceTotal
  deriving (Eq, Show)

-- | Complete writes for a fully retained log; Nothing for a truncated log.
provenanceWrites :: Provenance -> Maybe [Write]
provenanceWrites (Complete _ writes) = Just writes
provenanceWrites (Truncated _) = Nothing

provenanceCount :: Provenance -> ProvenanceTotal
provenanceCount (Complete total _) = total
provenanceCount (Truncated total) = total

data Barrier = Dmb | Dsb | Isb
  deriving (Eq, Show)

-- | A system register a kernel case writes.
data SystemRegister = Tpidrurw | Fpexc | Sctlr | Csselr
  deriving (Eq, Ord, Show)

-- | A CP15 cache maintenance operation a kernel case with cache registers records.
data Maintenance
  = Iciallu
  | Icimvau
  | Dcimvac
  | Dcisw
  | Dccmvac
  | Dccsw
  | Dccimvac
  | Dccisw
  | -- | The Cortex-R4 @mcr p15, 0, Rt, c15, c5, 0@.
    InvalidateAllData
  deriving (Bounded, Enum, Eq, Ord, Show)

-- | The value a write stored, zero-extended.
newtype WriteValue = WriteValue Word64
  deriving (Eq, Ord, Show)

data Ordered
  = OrderedWrite Write WriteValue
  | -- | A read of a device region, with the value it loaded.
    OrderedDeviceRead Write WriteValue
  | ObservedBarrier Barrier (Maybe GuestAddress)
  | OrderedSystemWrite SystemRegister Word32
  | -- | A maintenance operation and its Rt operand.
    OrderedMaintenance Maintenance Word32
  deriving (Show)

pattern OrderedBarrier :: Barrier -> Ordered
pattern OrderedBarrier barrier <- ObservedBarrier barrier _
  where OrderedBarrier barrier = ObservedBarrier barrier Nothing

{-# COMPLETE OrderedWrite, OrderedDeviceRead, OrderedBarrier, OrderedSystemWrite, OrderedMaintenance #-}

barrierPc :: Ordered -> Maybe GuestAddress
barrierPc (ObservedBarrier _ pc) = pc
barrierPc _ = Nothing

instance Eq Ordered where
  OrderedWrite lhs lv == OrderedWrite rhs rv = lhs == rhs && lv == rv
  OrderedDeviceRead lhs lv == OrderedDeviceRead rhs rv = lhs == rhs && lv == rv
  OrderedBarrier lhs == OrderedBarrier rhs = lhs == rhs
  OrderedSystemWrite lhs lv == OrderedSystemWrite rhs rv = lhs == rhs && lv == rv
  OrderedMaintenance lhs lv == OrderedMaintenance rhs rv = lhs == rhs && lv == rv
  _ == _ = False

-- | What a kernel case reports beyond a privileged case.
data KernelObservation = KernelObservation
  { -- | The provenance log's writes, device reads, barriers, system register writes and maintenance
    -- operations in execution order; Nothing when truncated.
    observedOrder :: Maybe [Ordered]
  , -- | Final TPIDRURW and FPEXC, each when the case declares it.
    observedTpidrurw :: Maybe Word32
  , observedFpexc :: Maybe Word32
  , -- | The word the case's last LDREX reserved; STREX and CLREX leave it.
    observedReserved :: Maybe GuestAddress
  }
  deriving (Eq, Show)

-- | One region's complete access bitmaps: bit @i@ of byte @i / 8@ is region byte @i@.
data Coverage = Coverage
  { coverageRead :: B.ByteString
  , coverageWritten :: B.ByteString
  , -- | Bytes read before their first write in the run.
    coverageExposed :: B.ByteString
  }
  deriving (Eq, Show)

data NativeObservation = NativeObservation
  { nativeStatus :: RunnerStatus
  , nativeRegisters :: M.Map Register Word32
  , nativeMemory :: [(RegionId, B.ByteString)]
  , nativeProvenance :: Provenance
  , nativeInstructions :: InstructionCount
  , nativeEngineError :: EngineError
  , -- | One row per declared region, in region order, for an access-coverage case.
    nativeCoverage :: Maybe [(RegionId, Coverage)]
  , -- | Present exactly for a kernel case.
    nativeKernel :: Maybe KernelObservation
  }
  deriving (Eq, Show)

data ObservationError
  = MissingStatus
  | EmptyStatus
  | MissingRunnerExit
  | MalformedRunnerExit
  | RunnerExitOutOfRange
  | ReturnedWithNonzeroExit
  | MissingEngineError
  | MalformedEngineError
  | EngineErrorOutOfRange
  | ReturnedWithEngineError Word32
  | MissingInstructions
  | MalformedInstructionCount
  | MissingProvenanceTotal
  | MalformedProvenanceTotal
  | MissingRegisters
  | UnknownRegister String
  | MalformedRegister Register
  | MissingRegister Register
  | MissingMemory
  | MalformedMemoryAddress RegionId
  | MemoryRegionCountMismatch Int Int
  | MemoryRegionAddressMismatch RegionId
  | MalformedMemoryBytes RegionId
  | MemoryRegionSizeMismatch RegionId
  | MissingProvenance
  | MalformedProvenanceKind
  | MalformedProvenanceAddress
  | MalformedProvenanceSize
  | MalformedProvenanceValue
  | MalformedProvenanceLimit
  | ProvenanceRetentionMismatch Word64 Int
  | ProvenanceCountMismatch ProvenanceTotal Int
  | MalformedBarrier
  | MalformedSystemWrite
  | MalformedMaintenance
  | KernelRowOutsideKernel
  | MalformedKernelRegisters
  | MalformedCoverage
  | CoverageRegionCountMismatch Int Int
  | CoverageRegionIdMismatch RegionId
  | MalformedCoverageBitmap RegionId
  | CoverageBitmapSizeMismatch RegionId
  deriving (Eq, Show)

lookupRegister :: Register -> NativeObservation -> Maybe Word32
lookupRegister register observation = M.lookup register (nativeRegisters observation)

-- The process exit the adapter validated against the runner payload.
reportRunnerExit :: Value -> Either ObservationError ExitCode
reportRunnerExit value = case get value "runner_exit" of
  Null -> Left MissingRunnerExit
  Number number -> case floatingOrInteger number :: Either Double Integer of
    Right exact
      | exact == 0 -> Right ExitSuccess
      | exact > 0 && exact <= 255 -> Right (ExitFailure (fromIntegral exact))
      | otherwise -> Left RunnerExitOutOfRange
    Left _ -> Left MalformedRunnerExit
  _ -> Left MalformedRunnerExit

observeNative :: ExitCode -> [Region] -> Value -> Either ObservationError NativeObservation
observeNative exit regions value = do
  status <- parseStatus value
  when (status == Returned && exit /= ExitSuccess) (Left ReturnedWithNonzeroExit)
  engineValue <- parseEngineError (get value "unicorn_error")
  let EngineError errorWord = engineValue
  when (status == Returned && errorWord /= 0) (Left (ReturnedWithEngineError errorWord))
  instructions <- requireCount "instructions" MissingInstructions MalformedInstructionCount value
  total <- requireCount "memory_provenance_total" MissingProvenanceTotal MalformedProvenanceTotal value
  limit <- case get value "memory_provenance_limit" of
    Null -> Right defaultProvenanceLimit
    _ -> requireCount "memory_provenance_limit" MalformedProvenanceLimit MalformedProvenanceLimit value
  registers <- parseRegisters (get value "registers")
  memory <- parseMemory regions (get value "memory")
  (provenance, ordered) <- parseProvenance limit total (get value "memory_provenance")
  coverage <- parseCoverage regions (get value "coverage")
  kernel <- case get value "kernel" of
    Null -> do
      when (any kernelRow ordered) (Left KernelRowOutsideKernel)
      pure Nothing
    registersValue -> do
      (tpidrurw, fpexc, monitor) <- parseKernelRegisters registersValue
      let order = case provenance of
            Complete _ _ -> Just ordered
            Truncated _ -> Nothing
      pure (Just (KernelObservation order tpidrurw fpexc monitor))
  pure
    NativeObservation
      { nativeStatus = status
      , nativeRegisters = registers
      , nativeMemory = memory
      , nativeProvenance = provenance
      , nativeInstructions = InstructionCount instructions
      , nativeEngineError = engineValue
      , nativeCoverage = coverage
      , nativeKernel = kernel
      }
  where
    kernelRow (OrderedWrite _ _) = False
    kernelRow (OrderedBarrier _) = False
    kernelRow _ = True

-- | Force every field of an observation, so a caller that keeps observations
-- for many cases does not retain the parsed report each one was built from.
evaluateObservation :: NativeObservation -> IO ()
evaluateObservation observation = do
  _ <- evaluate (nativeStatus observation)
  _ <- evaluate (sum (M.elems (nativeRegisters observation)))
  _ <- evaluate (sum [B.length bytes | (_, bytes) <- nativeMemory observation])
  _ <- evaluate (provenanceCount (nativeProvenance observation))
  case provenanceWrites (nativeProvenance observation) of
    Nothing -> pure ()
    Just writes -> do
      _ <- evaluate (sum (map writeWeight writes))
      pure ()
  _ <- evaluate (instructionCount (nativeInstructions observation))
  _ <- evaluate (engineError (nativeEngineError observation))
  case nativeCoverage observation of
    Nothing -> pure ()
    Just coverage -> do
      _ <- evaluate (sum [B.length (coverageRead c) + B.length (coverageWritten c) + B.length (coverageExposed c) | (_, c) <- coverage])
      pure ()
  case nativeKernel observation of
    Nothing -> pure ()
    Just kernel -> do
      _ <- evaluate (observedTpidrurw kernel)
      _ <- evaluate (observedFpexc kernel)
      _ <- evaluate (observedReserved kernel)
      case observedOrder kernel of
        Nothing -> pure ()
        Just order -> do
          _ <- evaluate (sum (map orderedWeight order))
          pure ()
  pure ()

writeWeight :: Write -> Int
writeWeight write = fromIntegral (guestAddress (writeAddress write)) + fromIntegral (writeBytes (writeLength write))

orderedWeight :: Ordered -> Int
orderedWeight ordered = case ordered of
  OrderedWrite write (WriteValue value) -> writeWeight write + fromIntegral value
  OrderedDeviceRead loaded (WriteValue value) -> writeWeight loaded + fromIntegral value
  OrderedBarrier _ -> 1
  OrderedSystemWrite _ word -> fromIntegral word
  OrderedMaintenance operation word -> fromEnum operation + fromIntegral word

renderObservationError :: ObservationError -> String
renderObservationError errorValue = case errorValue of
  MissingStatus -> "missing runner status"
  EmptyStatus -> "empty runner status"
  MissingRunnerExit -> "missing runner_exit"
  MalformedRunnerExit -> "malformed runner_exit"
  RunnerExitOutOfRange -> "runner_exit out of range"
  ReturnedWithNonzeroExit -> "status returned with nonzero process exit"
  MissingEngineError -> "missing unicorn_error"
  MalformedEngineError -> "malformed unicorn_error"
  EngineErrorOutOfRange -> "unicorn_error out of range"
  ReturnedWithEngineError value -> "status returned with unicorn_error " ++ show value
  MissingInstructions -> "missing instructions"
  MalformedInstructionCount -> "malformed instructions"
  MissingProvenanceTotal -> "missing memory_provenance_total"
  MalformedProvenanceTotal -> "malformed memory_provenance_total"
  MissingRegisters -> "missing registers"
  UnknownRegister name -> "unknown register " ++ name
  MalformedRegister register -> "malformed register " ++ registerLabel register
  MissingRegister register -> "missing register " ++ registerLabel register
  MissingMemory -> "missing memory"
  MalformedMemoryAddress ident -> "malformed address for region " ++ regionName ident
  MemoryRegionCountMismatch expected actual ->
    "memory region count " ++ show actual ++ " differs from " ++ show expected
  MemoryRegionAddressMismatch ident -> "memory region " ++ regionName ident ++ " address mismatch"
  MalformedMemoryBytes ident -> "malformed bytes for region " ++ regionName ident
  MemoryRegionSizeMismatch ident -> "memory region " ++ regionName ident ++ " size mismatch"
  MissingProvenance -> "missing memory provenance"
  MalformedProvenanceKind -> "malformed provenance kind"
  MalformedProvenanceAddress -> "malformed provenance address"
  MalformedProvenanceSize -> "provenance size out of range"
  MalformedProvenanceValue -> "malformed provenance write value"
  MalformedProvenanceLimit -> "malformed memory_provenance_limit"
  ProvenanceRetentionMismatch limit retained ->
    "provenance retention count " ++ show retained ++ " differs from " ++ show limit
  ProvenanceCountMismatch total retained ->
    "provenance count " ++ show retained ++ " differs from " ++ show (provenanceTotal total)
  MalformedBarrier -> "malformed provenance barrier"
  MalformedSystemWrite -> "malformed provenance system register write"
  MalformedMaintenance -> "malformed provenance maintenance operation"
  KernelRowOutsideKernel -> "provenance device read, system register write or maintenance operation outside a kernel case"
  MalformedKernelRegisters -> "malformed kernel registers"
  MalformedCoverage -> "malformed coverage"
  CoverageRegionCountMismatch expected actual ->
    "coverage region count " ++ show actual ++ " differs from " ++ show expected
  CoverageRegionIdMismatch ident -> "coverage region " ++ regionName ident ++ " id mismatch"
  MalformedCoverageBitmap ident -> "malformed coverage bitmap for region " ++ regionName ident
  CoverageBitmapSizeMismatch ident -> "coverage bitmap for region " ++ regionName ident ++ " size mismatch"

parseStatus :: Value -> Either ObservationError RunnerStatus
parseStatus value =
  case get value "status" of
    String _ ->
      let label = str (get value "status")
       in if null label then Left EmptyStatus else Right (runnerStatusFromLabel label)
    _ -> Left MissingStatus

requireCount :: String -> ObservationError -> ObservationError -> Value -> Either ObservationError Word64
requireCount key missing malformed value =
  case get value key of
    String _ -> maybe (Left malformed) Right (readDecimal (str (get value key)))
    _ -> Left missing

readDecimal :: String -> Maybe Word64
readDecimal text = case reads text :: [(Integer, String)] of
  [(value, "")]
    | value >= 0 && value <= 18446744073709551615 -> Just (fromIntegral value)
  _ -> Nothing

parseEngineError :: Value -> Either ObservationError EngineError
parseEngineError value = case value of
  Number number -> case floatingOrInteger number :: Either Double Integer of
    Right exact
      | exact >= 0 && exact <= 4294967295 -> Right (EngineError (fromIntegral exact))
      | otherwise -> Left EngineErrorOutOfRange
    Left _ -> Left MalformedEngineError
  _ -> Left MissingEngineError

parseRegisters :: Value -> Either ObservationError (M.Map Register Word32)
parseRegisters value = case value of
  Object _ -> do
    pairs <- forM (keys value) $ \name -> do
      register <- maybe (Left (UnknownRegister name)) Right (registerFromLabel name)
      word <- maybe (Left (MalformedRegister register)) Right (parseWord32 (str (get value name)))
      pure (register, word)
    let registers = M.fromList pairs
        missing = [register | register <- registerLabels, M.notMember register registers]
    case missing of
      (register : _) -> Left (MissingRegister register)
      [] -> Right registers
  _ -> Left MissingRegisters

parseMemory :: [Region] -> Value -> Either ObservationError [(RegionId, B.ByteString)]
parseMemory regions value = case value of
  Array _ -> do
    let entries = list value
    when (length entries /= length regions) (Left (MemoryRegionCountMismatch (length regions) (length entries)))
    pairs <- forM (zip regions entries) $ \(region, entry) -> do
      let ident = regionIdOf region
          expectedAddress = fromIntegral (baseAddress region) :: Word64
          expectedSize = fromIntegral (regionSize region) :: Int
      address <- maybe (Left (MalformedMemoryAddress ident)) (Right . fromIntegral) (parseWord32 (str (get entry "address")))
      when (address /= expectedAddress) (Left (MemoryRegionAddressMismatch ident))
      bytes <- maybe (Left (MalformedMemoryBytes ident)) Right (unhex (str (get entry "bytes")))
      when (B.length bytes /= expectedSize) (Left (MemoryRegionSizeMismatch ident))
      pure (ident, bytes)
    pure pairs
  _ -> Left MissingMemory

-- | One coverage row per declared region, in region order, when the case opted in.
parseCoverage :: [Region] -> Value -> Either ObservationError (Maybe [(RegionId, Coverage)])
parseCoverage _ Null = Right Nothing
parseCoverage regions value = case value of
  Array _ -> do
    let entries = list value
    when (length entries /= length regions) (Left (CoverageRegionCountMismatch (length regions) (length entries)))
    pairs <- forM (zip regions entries) $ \(region, entry) -> do
      let ident = regionIdOf region
          expected = fromIntegral ((regionSize region + 7) `div` 8) :: Int
      when (str (get entry "id") /= regionName ident) (Left (CoverageRegionIdMismatch ident))
      readBytes <- maybe (Left (MalformedCoverageBitmap ident)) Right (unhex (str (get entry "read")))
      writtenBytes <- maybe (Left (MalformedCoverageBitmap ident)) Right (unhex (str (get entry "written")))
      exposedBytes <- maybe (Left (MalformedCoverageBitmap ident)) Right (unhex (str (get entry "exposed")))
      when (B.length readBytes /= expected || B.length writtenBytes /= expected || B.length exposedBytes /= expected) (Left (CoverageBitmapSizeMismatch ident))
      pure (ident, Coverage readBytes writtenBytes exposedBytes)
    pure (Just pairs)
  _ -> Left MalformedCoverage

-- | Rows the runner retains unless a kernel case declares its retention.
defaultProvenanceLimit :: Word64
defaultProvenanceLimit = 4096

parseProvenance :: Word64 -> Word64 -> Value -> Either ObservationError (Provenance, [Ordered])
parseProvenance limit total value = case value of
  Array _ -> do
    let entries = list value
    parsed <- forM entries $ \entry -> case str (get entry "kind") of
      "write" -> (\row stored -> Just (OrderedWrite row stored)) <$> access entry <*> writeValue entry
      "read" -> Nothing <$ access entry
      "device_read" -> (\row loaded -> Just (OrderedDeviceRead row loaded)) <$> access entry <*> writeValue entry
      "barrier" -> do
        kind <- barrier (str (get entry "barrier"))
        pc <- case get entry "pc" of
          Null -> pure Nothing
          raw -> maybe (Left MalformedProvenanceAddress) (Right . Just . GuestAddress . fromIntegral) (parseWord32 (str raw))
        pure (Just (ObservedBarrier kind pc))
      "system" -> Just <$> systemWrite entry
      "maintenance" -> Just <$> maintenance entry
      _ -> Left MalformedProvenanceKind
    let ordered = [row | Just row <- parsed]
        writes = [write | OrderedWrite write _ <- ordered]
    provenance <-
      if total > limit
        then do
          when (fromIntegral (length entries) /= limit) (Left (ProvenanceRetentionMismatch limit (length entries)))
          pure (Truncated (ProvenanceTotal total))
        else do
          when (fromIntegral (length entries) /= total) (Left (ProvenanceCountMismatch (ProvenanceTotal total) (length entries)))
          pure (Complete (ProvenanceTotal total) writes)
    pure (provenance, ordered)
  _ -> Left MissingProvenance
  where
    writeValue entry = case str (get entry "value") of
      '0' : 'x' : digits
        | length digits == 16 && all isHexDigit digits
        , [(stored, "")] <- readHex digits -> Right (WriteValue stored)
      _ -> Left MalformedProvenanceValue
    access entry = do
      address <- maybe (Left MalformedProvenanceAddress) (Right . GuestAddress . fromIntegral) (parseWord32 (str (get entry "address")))
      size <- case get entry "size" of
        Number number -> case floatingOrInteger number :: Either Double Integer of
          Right exact
            | exact >= 1 && exact <= 8 -> Right (WriteBytes (fromIntegral exact))
          _ -> Left MalformedProvenanceSize
        _ -> Left MalformedProvenanceSize
      pure (Write address size)
    barrier "dmb" = Right Dmb
    barrier "dsb" = Right Dsb
    barrier "isb" = Right Isb
    barrier _ = Left MalformedBarrier
    systemWrite entry = do
      register <- case str (get entry "register") of
        "tpidrurw" -> Right Tpidrurw
        "fpexc" -> Right Fpexc
        "sctlr" -> Right Sctlr
        "csselr" -> Right Csselr
        _ -> Left MalformedSystemWrite
      written <- maybe (Left MalformedSystemWrite) Right (parseWord32 (str (get entry "value")))
      pure (OrderedSystemWrite register written)
    maintenance entry = do
      operation <- case str (get entry "operation") of
        "iciallu" -> Right Iciallu
        "icimvau" -> Right Icimvau
        "dcimvac" -> Right Dcimvac
        "dcisw" -> Right Dcisw
        "dccmvac" -> Right Dccmvac
        "dccsw" -> Right Dccsw
        "dccimvac" -> Right Dccimvac
        "dccisw" -> Right Dccisw
        "invalidate_all_data" -> Right InvalidateAllData
        _ -> Left MalformedMaintenance
      operand <- maybe (Left MalformedMaintenance) Right (parseWord32 (str (get entry "value")))
      pure (OrderedMaintenance operation operand)

parseKernelRegisters :: Value -> Either ObservationError (Maybe Word32, Maybe Word32, Maybe GuestAddress)
parseKernelRegisters value = case value of
  Object _
    | all (`elem` ["tpidrurw", "fpexc", "reserved"]) (keys value) ->
        (,,) <$> register "tpidrurw" <*> register "fpexc" <*> (fmap (GuestAddress . fromIntegral) <$> register "reserved")
  _ -> Left MalformedKernelRegisters
  where
    register key
      | key `elem` keys value = maybe (Left MalformedKernelRegisters) (Right . Just) (parseWord32 (str (get value key)))
      | otherwise = Right Nothing

regionIdOf :: Region -> RegionId
regionIdOf region = RegionId (str (get (description region) "id"))

regionBounds :: [Region] -> [(RegionId, GuestAddress, Int)]
regionBounds regions =
  [ (regionIdOf region, GuestAddress (fromIntegral (baseAddress region)), fromIntegral (regionSize region))
  | region <- regions
  ]

regionInitialBytes :: [Region] -> [(RegionId, B.ByteString)]
regionInitialBytes regions = [(regionIdOf region, regionBytes region) | region <- regions]

parseWord32 :: String -> Maybe Word32
parseWord32 ('0' : 'x' : digits) = parseDigits digits
parseWord32 digits = parseDigits digits

parseDigits :: String -> Maybe Word32
parseDigits digits
  | null digits || length digits > 8 || not (all isHexDigit digits) = Nothing
  | otherwise =
      case readHex digits :: [(Word32, String)] of
        [(value, "")] -> Just value
        _ -> Nothing

unhex :: String -> Maybe B.ByteString
unhex text
  | odd (length text) = Nothing
  | otherwise = B.pack <$> go text
  where
    go [] = Just []
    go (highChar : lowChar : rest) = do
      high <- digit highChar
      low <- digit lowChar
      ((high * 16 + low) :) <$> go rest
    go _ = Nothing
    digit char
      | char >= '0' && char <= '9' = Just (fromIntegral (fromEnum char - fromEnum '0'))
      | char >= 'a' && char <= 'f' = Just (fromIntegral (fromEnum char - fromEnum 'a' + 10))
      | otherwise = Nothing

hexWord32 :: Word32 -> String
hexWord32 value = "0x" ++ replicate (8 - length text) '0' ++ text
  where
    text = showHex value ""
