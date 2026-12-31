{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- The native case document shared by the transaction qualification and the stage runs.
module CaseEncoding where

import Data.Aeson (Value, object, (.=))
import Data.Aeson.Key (fromString)
import qualified Data.ByteString as B
import Data.List (nub)
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.Sha256 (sha256, sha256Hex)
import Scenarios hiding (base)

hex :: Word32 -> String
hex = N.hexWord32
bytesHex :: B.ByteString -> String
bytesHex = concatMap (drop 8 . hex . fromIntegral) . B.unpack
registers :: [(N.Register, Word32)] -> Value
registers values = object [fromString (N.registerLabel register) .= hex value | (register,value) <- values]
patchJson :: Patch -> Value
patchJson (Patch (Address address) bytes) = object ["address" .= hex address,"offset" .= (0::Int),"hex" .= bytesHex bytes]
callJson :: Call -> Value
callJson (Call _ inputs outputs writes) = object ["inputs" .= registers inputs,"outputs" .= registers outputs,"reads" .= ([]::[Value]),"writes" .= map patchJson writes]
callJson (ScriptCall _ inputs outputs memoryReads memoryWrites) = object ["inputs" .= registers inputs,"outputs" .= registers outputs,"reads" .= map memoryJson memoryReads,"writes" .= map memoryJson memoryWrites]
memoryJson :: MemoryContract -> Value
memoryJson (Absolute patch) = patchJson patch
memoryJson (Relative register offset bytes) = object ["register" .= N.registerLabel register,"offset" .= offset,"hex" .= bytesHex bytes]
memoryJson (Indirect register offset bytes) = object ["indirect_register" .= N.registerLabel register,"offset" .= offset,"hex" .= bytesHex bytes]
eventJson :: Call -> Value
eventJson current = object ["address" .= hex (addressWord (callAddress current)),"inputs" .= registers (callInputs current),"outputs" .= registers (callOutputs current)]

apply :: Word32 -> B.ByteString -> [Patch] -> B.ByteString
apply base = foldl update
 where
  update bytes (Patch (Address address) value)
    | address >= base && fromIntegral (address-base) + B.length value <= B.length bytes = let offset = fromIntegral (address-base) in B.take offset bytes <> value <> B.drop (offset+B.length value) bytes
    | otherwise = bytes
data Piece = Piece String Word32 String B.ByteString deriving (Eq,Show)
pieceName :: Piece -> String
pieceName (Piece name _ _ _) = name
pieceBytes :: Piece -> B.ByteString
pieceBytes (Piece _ _ _ bytes) = bytes
pieceRegion :: Piece -> Value
pieceRegion (Piece name address permissions bytes) = object ["id" .= name,"address" .= hex address,"size" .= B.length bytes,"permissions" .= permissions,"initial" .= object ["artifact" .= name,"offset" .= (0::Int),"length" .= B.length bytes]]
artifact :: Piece -> Value
artifact piece = object ["id" .= pieceName piece,"path" .= (pieceName piece++".bin"),"size" .= B.length (pieceBytes piece),"sha256" .= sha256Hex (sha256 (pieceBytes piece))]

data Expectation = Expectation
  { expectationStatus :: N.RunnerStatus
  , expectationRegisters :: [(N.Register,Word32)]
  }

-- One native case, independent of the scenario record that produced it.
data CaseSpec = CaseSpec
  { specId :: String
  , specArguments :: [Word32]
  , specInitial :: [Patch]
  , specFinal :: [Patch]
  , specCalls :: [Call]
  , specExpectation :: Expectation
  , specProvenance :: String
  -- Delete the case directory after a pass. False keeps the wire and the native report.
  , specPrune :: Bool
  }

scenarioProvenance :: String
scenarioProvenance = "X-M1 1.50 develop transaction; admitted stock extents and scripted retained service ABI"

initialRegisters :: CaseSpec -> Value
initialRegisters spec = registers (zip [N.R0,N.R1,N.R2,N.R3] (take 4 (specArguments spec++repeat 0)) ++ preserved ++ [(N.R12,0),(N.Sp,stackTop),(N.Lr,exit),(N.Cpsr,0x10)])
preserved :: [(N.Register,Word32)]
preserved = zip [N.R4,N.R5,N.R6,N.R7,N.R8,N.R9,N.R10,N.R11] [0x44444444,0x55555555,0x66666666,0x77777777,0x88888888,0x99999999,0xaaaaaaaa,0xbbbbbbbb]

caseValue :: String -> Word32 -> [(Word32,Int)] -> CaseSpec -> [Piece] -> Value
caseValue side entry functions spec pieces = caseDocument DefaultEnvelope side entry functions spec (map artifact pieces) (map pieceRegion pieces)

-- Resource8 is the native contract's profile of 8 MiB and 16,000,000 instructions.
data Envelope = DefaultEnvelope | Resource8 deriving (Eq, Show)

caseDocument :: Envelope -> String -> Word32 -> [(Word32,Int)] -> CaseSpec -> [Value] -> [Value] -> Value
caseDocument envelope side entry functions spec artifacts regions = object (["memory_profile" .= ("resource8"::String) | envelope == Resource8] ++
  ["schema_version" .= (1::Int),"id" .= (specId spec++"-"++side),"origin" .= ("synthetic"::String)
  ,"provenance" .= specProvenance spec
  ,"cpu" .= object ["architecture" .= ("arm"::String),"model" .= ("cortex-r5f"::String),"mode" .= ("arm"::String),"endian" .= ("little"::String)]
  ,"artifacts" .= artifacts,"entry" .= hex entry,"exit" .= hex exit,"registers" .= initialRegisters spec,"regions" .= regions
  ,"functions" .= [object ["address" .= hex address,"size" .= size] | (address,size) <- functions,all (\target -> not (address <= target && target < address + fromIntegral size)) callTargets]
  ,"stubs" .= [object ["address" .= hex address,"calls" .= [callJson current | current <- specCalls spec,callAddress current == Address address]] | Address address <- nub (map callAddress (specCalls spec))]
  ,"limits" .= object ["instructions" .= (case envelope of DefaultEnvelope -> 4000000; Resource8 -> 16000000 :: Int),"wall_ms" .= (case envelope of DefaultEnvelope -> 4000; Resource8 -> 10000 :: Int)]
  ,"expected" .= object ["status" .= N.runnerStatusLabel (expectationStatus (specExpectation spec)),"registers" .= registers (expectationRegisters (specExpectation spec)),"memory" .= ([]::[Value]),"events" .= map eventJson (specCalls spec)]
  ,"exclusions" .= (["Caller-clobbered registers and private stack bytes are not interface results; callback control identity cells [0x9a3014,0x9a301c) are relocated. Every other writable byte and ordered service event is checked." ]::[String])])
 where callTargets = [addressWord (callAddress current) | current <- specCalls spec]

