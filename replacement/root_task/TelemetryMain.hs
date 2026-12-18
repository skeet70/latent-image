{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (FromJSON(..), Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Int (Int32)
import Data.Word (Word16, Word32)
import qualified FujiAF.Host as H
import qualified Replacement.Trace.Layout as T
import System.Environment (getArgs)

newtype RootSite = RootSite Word16 deriving (Eq)
newtype TargetPc = TargetPc Word32 deriving (Eq)
newtype ContinuationPc = ContinuationPc Word32
newtype ReturnedR0 = ReturnedR0 Word32

data Entry = Entry RootSite TargetPc ContinuationPc
data Call = Returned Entry ReturnedR0 | InFlight Entry

data Link = Link { traceBase :: Word32, buildId :: Word32 }
instance FromJSON Link where
  parseJSON = withObject "Root trace link" $ \o -> Link <$> o .: "trace_address" <*> o .: "build_id"

data Refusal = WrongExtent | WrongHeader | Uncommitted | Loss | WrongInit | WrongRecord | Unpaired
  deriving (Show)

data Capture = NotInitialized | Initialized [Call]

rootContext :: Word32
rootContext = 104

parseEntry :: T.Record -> Either Refusal Entry
parseEntry r
  | T.kindFromByte (T.recordKindByte r) == Just T.RetainedEnter
    && fromIntegral (T.recordContext r) == rootContext
    && T.recordSite r > 0 && T.recordSite r <= 27 =
      Right (Entry (RootSite (T.recordSite r)) (TargetPc (T.recordWord0 r)) (ContinuationPc (T.recordWord1 r)))
  | otherwise = Left WrongRecord

calls :: [T.Record] -> Either Refusal [Call]
calls [] = Right []
calls (entry : rest) = do
  opened@(Entry site target _) <- parseEntry entry
  case rest of
    [] -> Right [InFlight opened]
    ret : remaining
      | T.kindFromByte (T.recordKindByte ret) == Just T.RetainedReturn
        && fromIntegral (T.recordContext ret) == rootContext && RootSite (T.recordSite ret) == site
        && TargetPc (T.recordWord0 ret) == target -> (Returned opened (ReturnedR0 (T.recordWord1 ret)) :) <$> calls remaining
      | otherwise -> Left Unpaired

decode :: Link -> B.ByteString -> Either Refusal Capture
decode link bytes = do
  unless (B.length bytes == T.traceBytes) (Left WrongExtent)
  if B.all (== 0) bytes then pure NotInitialized else do
    header <- either (const (Left WrongHeader)) Right (T.parseHeader bytes)
    unless (T.headerBase header == traceBase link && T.headerBuildId header == buildId link && T.headerClockSource header == 0x57304b54
      && T.headerClockHz header == 100 && T.headerClockModulus header == 0 && null (T.headerHalts header)) (Left WrongHeader)
    let slice at count = B.take count (B.drop at bytes)
        statuses = T.parseStatuses (B.drop T.statusOffset bytes)
        getRecord at = T.parseRecord (slice at T.recordBytes)
        cleanStatus status = all (== 0) [T.keepDropped status, T.wrapWritten status, T.wrapActive status,
          T.panics status, T.preInitDropped status, T.unmaskedCalls status, T.rejectedCalls status,
          T.storageUntrusted status, T.storageSite status, T.storageCommand status, T.storageDetail status,
          T.storageClock status, T.refusalCommitted status] && T.milestones status == 1
        initAt core = getRecord (T.keepOffset core) == T.Record (T.headerInitClock header) 0 10 0 0 (fromIntegral core)
        claimed = map T.keepClaimed statuses
        cleanRecords core n = B.all (== 0) (slice (T.keepOffset core + n * T.recordBytes) (T.coreStride - n * T.recordBytes))
    unless (claimed == map T.keepCommitted statuses && all (<= fromIntegral T.keepCapacity) claimed) (Left Uncommitted)
    unless (all cleanStatus statuses && B.all (== 0) (slice T.panicOffset (T.coreOffset - T.panicOffset))
      && B.all (== 0) (B.drop T.censusOffset bytes)) (Left Loss)
    case claimed of
      [count, 1] | count >= 1 && initAt 0 && initAt 1 -> do
        let n = fromIntegral count
        unless (cleanRecords 0 n && cleanRecords 1 1) (Left Uncommitted)
        Initialized <$> calls [getRecord (T.keepOffset 0 + i * T.recordBytes) | i <- [1 .. n - 1]]
      _ -> Left WrongInit

callValue :: Call -> Value
callValue call = case call of
  Returned entry (ReturnedR0 r0) -> value entry (Just r0)
  InFlight entry -> value entry Nothing
  where
    value :: Entry -> Maybe Word32 -> Value
    value (Entry (RootSite site) (TargetPc target) (ContinuationPc resume)) result = object
      ["site" .= site, "target" .= target, "continuation" .= resume, "returned_r0" .= result]

data Registration
  = EmptyRegistration
  | RegistrationIntent Word32
  | RegistrationReturned Int32 Int32 Word32 Word32

decodeRegistration :: B.ByteString -> Either Refusal Registration
decodeRegistration bytes = do
  unless (B.length bytes == 32) (Left WrongExtent)
  let w n = T.word32At bytes (n * 4)
  unless (w 1 == 1 && w 2 == 0x69d298 && w 7 == 0) (Left WrongHeader)
  case w 0 of
    0 | all ((== 0) . w) [3 .. 6] -> Right EmptyRegistration
    1 -> Right (RegistrationIntent (w 5))
    2 -> Right (RegistrationReturned (fromIntegral (w 3)) (fromIntegral (w 4)) (w 5) (w 6))
    _ -> Left WrongRecord

registrationValue :: Registration -> Value
registrationValue capture = object ("call_site" .= (0x69d298 :: Word32) : case capture of
  EmptyRegistration -> ["state" .= ("empty" :: String)]
  RegistrationIntent entered -> ["state" .= ("intent" :: String), "entered_tick" .= entered, clock]
  RegistrationReturned status token entered returned ->
    ["state" .= ("returned" :: String), "raw_status" .= status, "raw_token" .= token,
     "entered_tick" .= entered, "returned_tick" .= returned, clock])
  where clock = "clock" .= ("core0-kernel-tick" :: String)

data RootPhase
  = EmptyRoot | EnteredRoot | CreatingResources | ResourceLoopReturned | CheckingInitA | InitARefused
  | CheckingInitB | InitBRefused | AlternateStartup | Registering | RegistrationDone
  | CleanupRequested | CleanupReturned
  deriving (Eq, Ord, Enum, Bounded)

phaseName :: RootPhase -> String
phaseName EmptyRoot = "empty"
phaseName EnteredRoot = "entered"
phaseName CreatingResources = "creating-resources"
phaseName ResourceLoopReturned = "resource-loop-returned"
phaseName CheckingInitA = "checking-init-a"
phaseName InitARefused = "init-a-refused"
phaseName CheckingInitB = "checking-init-b"
phaseName InitBRefused = "init-b-refused"
phaseName AlternateStartup = "alternate-startup"
phaseName Registering = "registering"
phaseName RegistrationDone = "registration-returned"
phaseName CleanupRequested = "cleanup-requested"
phaseName CleanupReturned = "cleanup-returned"

decodeMilestones :: B.ByteString -> Either Refusal Value
decodeMilestones bytes = do
  unless (B.length bytes == 64) (Left WrongExtent)
  let w n = T.word32At bytes (n * 4)
      signed n = fromIntegral (w n) :: Int32
      count = w 4
      failures = w 5
      firstId = w 6
  unless (w 1 == 1 && w 13 == 0) (Left WrongHeader)
  unless (w 0 <= fromIntegral (fromEnum (maxBound :: RootPhase))) (Left WrongRecord)
  let phase = toEnum (fromIntegral (w 0)) :: RootPhase
  unless (count <= 97 && failures <= count
    && (if failures == 0 then firstId == 0 && w 7 == 0 else firstId > 0 && firstId <= count && w 7 /= 0)
    && (phase < ResourceLoopReturned || count == 97)
    && (phase >= CreatingResources || count == 0)
    && (phase /= EmptyRoot || all ((== 0) . w) [2 .. 15])
    && (phase /= InitARefused || w 8 /= 0)
    && (phase /= InitBRefused || w 9 /= 0)
    && w 14 <= 1 && (w 14 == 0 || phase >= Registering)) (Left WrongRecord)
  pure (object
    [ "phase" .= phaseName phase
    , "clock" .= ("core0-kernel-tick" :: String)
    , "entered_tick" .= if phase == EmptyRoot then Nothing else Just (w 2)
    , "phase_tick" .= if phase == EmptyRoot then Nothing else Just (w 3)
    , "resource_returns" .= count
    , "resource_failures" .= failures
    , "first_resource_failure" .= if failures == 0 then Nothing
        else Just (object ["id" .= firstId, "raw_status" .= signed 7])
    , "init_a_status" .= if phase < InitARefused then Nothing else Just (signed 8)
    , "init_b_status" .= if phase < InitBRefused then Nothing else Just (signed 9)
    , "registration" .= if phase < RegistrationDone then Nothing
        else Just (object ["raw_status" .= signed 10, "raw_token" .= signed 11])
    , "cleanup_status" .= if phase /= CleanupReturned then Nothing else Just (signed 12)
    , "callback_entered_tick" .= if w 14 == 0 then Nothing else Just (w 15)
    ])

main :: IO ()
main = getArgs >>= \args -> case args of
  ["milestones", capture] -> do
    bytes <- H.readRegular 64 capture
    result <- either (H.failH . show) pure (decodeMilestones bytes)
    L.putStrLn (encode result)
  ["registration", capture] -> do
    bytes <- H.readRegular 32 capture
    result <- either (H.failH . show) pure (decodeRegistration bytes)
    L.putStrLn (encode (registrationValue result))
  [manifest, capture] -> do
    link <- H.readRegular 65536 manifest >>= either H.failH pure . eitherDecodeStrict'
    bytes <- H.readRegular (fromIntegral T.traceBytes) capture
    result <- either (H.failH . show) pure (decode link bytes)
    L.putStrLn (encode (case result of
      NotInitialized -> object ["initialized" .= False]
      Initialized events -> object ["initialized" .= True, "calls" .= map callValue events]))
  _ -> H.failH "usage: root-telemetry-check (STAGED_JSON TRACE_BIN | registration RECORD_BIN | milestones RECORD_BIN)"
