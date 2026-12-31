{-# LANGUAGE GHC2021 #-}
-- Rewrites the service calls a step's plan names into the kernel calls and memory effects that
-- both stock's services and ours leave, so one script fits both sides.
module EndpointLowering (stepTask, lowerDiagnostics, lowerObjects, lowerRtos) where

import qualified Data.ByteString as B
import Data.Bits (shiftL, (.|.))
import qualified Data.List as List
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import PipelineModel
import qualified ImagePlanesScenarios as ImagePlanes
import qualified BuffersScenarios as Buffers
import qualified DiagnosticLoggingScenarios as Logging
import Scenarios

-- The task number the step scripts return from the kernel.
stepTask :: Word32
stepTask = 0x123

-- `image` is image 5, which holds the log texts.
lowerDiagnostics :: B.ByteString -> StageScenario -> StageScenario
lowerDiagnostics image scenario = scenario
  {stageInitial = stageInitial scenario ++ [Patch (Address traceBuffer) (B.replicate 1024 0xa5)] ++ Logging.traceInitial traceBuffer 7 29999 0x12345678 ++ Logging.textInitial textBuffer 64 calendar
  ,stageFinal = stageFinal scenario ++ overlay (traceEffects ++ textEffects)
  ,stageCalls = concatMap lower (stageCalls scenario)}
 where
  traceBuffer = 0x009d0000
  textBuffer = 0x009e0000
  calendar = Logging.CalendarFields 26 11 10 14 15 16
  traces = [register N.R0 (callInputs retained) .|. if callAddress retained == Address 0xeb0ccc then 0x10000000 else 0 | retained <- stageCalls scenario,callAddress retained `elem` [Address 0xeb0cbc,Address 0xeb0ccc]]
  texts = [retained | retained <- stageCalls scenario,callAddress retained == Address 0x726658]
  traceEffects = concat [Logging.traceEffects traceBuffer (7+index) 29999 0x12345678 operation | (index,operation) <- zip [0..] traces]
  textEffects = concat [Logging.textEffects textBuffer (64+index*40) (register N.R0 (callInputs retained)) (B.take 32 (B.drop (fromIntegral (register N.R1 (callInputs retained)-0xbf1a00)) image)) calendar | (index,retained) <- zip [0..] texts]
  lower retained
    | callAddress retained == Address 0x726658 = Logging.textCalls
    | callAddress retained `elem` [Address 0xeb0cbc,Address 0xeb0ccc] = Logging.traceCalls
    | otherwise = [retained]

-- The last value each byte is given.
overlay :: [Patch] -> [Patch]
overlay patches = [Patch (Address address) (B.singleton value) | (address,value) <- List.nubBy (\first second -> fst first == fst second) (reverse [(address+fromIntegral offset,value) | Patch (Address address) content <- patches,(offset,value) <- zip [0::Int ..] (B.unpack content)])]

lowerObjects :: StageScenario -> StageScenario
lowerObjects scenario
  | null bindings = scenario
  | otherwise = scenario
      {stageInitial = stageInitial scenario ++ Buffers.objectLookupInitial (state+0x7c) 7 0 [(group,kind,address,planeAt address) | (group,kind,address) <- bindings]
      ,stageCalls = concatMap lower (stageCalls scenario)}
 where
  bindings = List.nub [(register N.R1 (callInputs retained),register N.R2 (callInputs retained),register N.R0 (callOutputs retained)) | retained <- stageCalls scenario,callAddress retained == Address 0xe44dbc]
  lower retained
    | callAddress retained == Address 0xe44dbc = Buffers.criticalCalls
    | otherwise = [retained]
  planeAt address = Buffers.Plane (field 0) (field 4) (field 8) (field 12) (field 16) (field 20) (field 24)
   where field offset = sum [fromIntegral (byteAt (address+offset+index)) `shiftL` fromIntegral (index*8) | index <- [0..3]]
  byteAt address = case [B.index content (fromIntegral (address-start)) | Patch (Address start) content <- stageInitial scenario,address >= start,fromIntegral (address-start) < B.length content] of
    [] -> 0
    values -> last values

lowerRtos :: StageScenario -> StageScenario
lowerRtos scenario = scenario
  {stageInitial = ImagePlanes.priorityInitial stepTask ++ stageInitial scenario
  ,stageCalls = concatMap rtosCall (stageCalls scenario)
  ,stageFinal = stageFinal scenario ++ [word (register N.R0 (callInputs retained)+(stepTask+5)*4) 1 | retained <- stageCalls scenario,callAddress retained == Address 0xe4eca8]}

rtosCall :: Call -> [Call]
rtosCall retained
  | callAddress retained == Address 0x723cb8 = ImagePlanes.currentTaskCalls (register N.R0 (callOutputs retained))
  | callAddress retained == Address 0x723a14 = ImagePlanes.priorityCalls (register N.R0 (callInputs retained)) (register N.R1 (callInputs retained))
  | callAddress retained == Address 0x724638 = ImagePlanes.signalCurrentCalls stepTask (register N.R0 (callOutputs retained))
  | callAddress retained == Address 0xe4eca8 = ImagePlanes.currentTaskCalls stepTask
  | otherwise = [retained]

register :: N.Register -> [(N.Register,Word32)] -> Word32
register name values = case List.lookup name values of
  Just value -> value
  Nothing -> error "missing RTOS service argument"
