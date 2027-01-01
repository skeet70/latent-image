{-# LANGUAGE OverloadedStrings #-}
module Replacement.RootTask.BoundaryReceipt
  ( Receipt(..), Phase(..), Mode(..), Submission(..), Registration(..), Cleanup(..), Refusal(..)
  , TimedReceipt(..), CallTicks(..), Tick(..)
  , receiptBytes, initialReceipt, decodeBoundary, receiptValue
  ) where

import Control.Monad (unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits (complement)
import qualified Data.ByteString as B
import Data.Int (Int32)
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U

data Phase = Entered | CheckingInitA | InitARefused | CheckingInitB | InitBRefused
  | ModeInFlight | ModeReturned | LaterInFlight | LaterHandback | RegistrationInFlight
  | RegistrationReturned | CleanupRequested | CleanupReturned
  deriving (Bounded, Enum, Eq, Ord, Show)

data Mode = ModeAbsent | ModePending | AlternateMode | LaterMode Word32 deriving (Eq, Show)
data Submission = SubmissionAbsent | SubmissionPending | SubmissionHandback deriving (Eq, Show)
data Registration = RegistrationAbsent | RegistrationPending | RegistrationReturn Int32 Word32
  deriving (Eq, Show)
data Cleanup = CleanupAbsent | CleanupPending | CleanupHandback Int32 deriving (Eq, Show)

data Receipt = Receipt
  { phase :: Phase
  , initRefusal :: Maybe Int32
  , mode :: Mode
  , submission :: Submission
  , registration :: Registration
  , cleanup :: Cleanup
  } deriving (Eq, Show)

newtype Tick = Tick Word32 deriving (Eq, Show)

data CallTicks = CallTicks
  { entryTick :: Maybe Tick
  , returnTick :: Maybe Tick
  } deriving (Eq, Show)

data TimedReceipt = TimedReceipt
  { observedReceipt :: Receipt
  , modeTicks :: CallTicks
  , submissionTicks :: CallTicks
  , registrationTicks :: CallTicks
  , cleanupTicks :: CallTicks
  } deriving (Eq, Show)

data Refusal = WrongExtent | Unpaired | WrongSchema | Uncommitted | WrongSequence | WrongPayload
  deriving (Eq, Show)

receiptBytes :: Int
receiptBytes = 128

schema :: Word32
schema = 0x32425452

initialReceipt :: B.ByteString
initialReceipt = U.putWord32 schema <> B.replicate (receiptBytes - 4) 0

decodeBoundary :: B.ByteString -> B.ByteString -> Either Refusal TimedReceipt
decodeBoundary low high = do
  unless (B.length low == receiptBytes && B.length high == receiptBytes) (Left WrongExtent)
  unless (low == high) (Left Unpaired)
  let w n = U.word32At low (4 * n)
      seqNo = w 31
      sample n expected
        | expected && w (n + 1) == complement (w n) = Right (w n)
        | not expected && w n == 0 && w (n + 1) == 0 = Right 0
        | otherwise = Left WrongPayload
  unless (w 0 == schema && all ((== 0) . w) [28 .. 30]) (Left WrongSchema)
  unless (seqNo /= 0 && w 1 == seqNo) (Left Uncommitted)
  unless (seqNo <= 1 + fromIntegral (fromEnum (maxBound :: Phase))) (Left WrongSequence)
  let step = toEnum (fromIntegral seqNo - 1)
      initFailed = step == InitARefused || step == InitBRefused
  initRaw <- sample 2 initFailed
  modeRaw <- sample 4 (step >= ModeReturned)
  registrationRaw <- sample 6 (step >= RegistrationReturned)
  token <- sample 8 (step >= RegistrationReturned)
  cleanupRaw <- sample 10 (step == CleanupReturned)
  unless ((not initFailed || initRaw /= 0) && (step <= ModeReturned || modeRaw /= 0)) (Left WrongPayload)
  let tick boundary =
        let present = step >= boundary
            offset = 12 + 2 * (fromEnum boundary - fromEnum ModeInFlight)
        in (\raw -> if present then Just (Tick raw) else Nothing) <$> sample offset present
      callTicks entry handback = CallTicks <$> tick entry <*> tick handback
      observed = Receipt
        { phase = step
        , initRefusal = if initFailed then Just (fromIntegral initRaw) else Nothing
        , mode = case compare step ModeReturned of
            LT | step == ModeInFlight -> ModePending
               | otherwise -> ModeAbsent
            _ | modeRaw == 0 -> AlternateMode
              | otherwise -> LaterMode modeRaw
        , submission = case compare step LaterInFlight of
            LT -> SubmissionAbsent
            EQ -> SubmissionPending
            GT -> SubmissionHandback
        , registration = case compare step RegistrationReturned of
            LT | step == RegistrationInFlight -> RegistrationPending
               | otherwise -> RegistrationAbsent
            _ -> RegistrationReturn (fromIntegral registrationRaw) token
        , cleanup = case compare step CleanupRequested of
            LT -> CleanupAbsent
            EQ -> CleanupPending
            GT -> CleanupHandback (fromIntegral cleanupRaw)
        }
  TimedReceipt observed <$> callTicks ModeInFlight ModeReturned <*> callTicks LaterInFlight LaterHandback
    <*> callTicks RegistrationInFlight RegistrationReturned <*> callTicks CleanupRequested CleanupReturned

receiptValue :: TimedReceipt -> Value
receiptValue timed = object
  [ "sequence" .= (fromEnum (phase receipt) + 1)
  , "clock" .= ("core0-kernel-tick" :: String)
  , "ticks" .= object
      [ "mode" .= callTickValue (modeTicks timed)
      , "later_submission" .= callTickValue (submissionTicks timed)
      , "registration" .= callTickValue (registrationTicks timed)
      , "cleanup" .= callTickValue (cleanupTicks timed)
      ]
  , "phase" .= phaseName (phase receipt)
  , "init_refusal_raw_status" .= initRefusal receipt
  , "mode" .= (case mode receipt of
      ModeAbsent -> state "absent"
      ModePending -> state "in-flight"
      AlternateMode -> object ["state" .= ("alternate" :: String), "raw_result" .= (0 :: Word32)]
      LaterMode raw -> object ["state" .= ("later" :: String), "raw_result" .= raw])
  , "later_submission" .= (case submission receipt of
      SubmissionAbsent -> state "absent"
      SubmissionPending -> state "in-flight"
      SubmissionHandback -> state "handback")
  , "registration" .= (case registration receipt of
      RegistrationAbsent -> state "absent"
      RegistrationPending -> state "in-flight"
      RegistrationReturn raw token -> object
        [ "state" .= (if raw == 0 then "returned" else "refused" :: String)
        , "raw_status" .= raw, "raw_token" .= token
        ])
  , "cleanup" .= (case cleanup receipt of
      CleanupAbsent -> state "absent"
      CleanupPending -> state "requested"
      CleanupHandback raw -> object ["state" .= ("returned" :: String), "raw_status" .= raw])
  ]
  where
    receipt = observedReceipt timed
    callTickValue ticks = object
      [ "entry_tick" .= fmap rawTick (entryTick ticks)
      , "return_tick" .= fmap rawTick (returnTick ticks)
      ]
    rawTick (Tick raw) = raw

    state :: String -> Value
    state label = object ["state" .= label]
    phaseName :: Phase -> String
    phaseName step = case step of
      Entered -> "entered"
      CheckingInitA -> "checking-init-a"
      InitARefused -> "init-a-refused"
      CheckingInitB -> "checking-init-b"
      InitBRefused -> "init-b-refused"
      ModeInFlight -> "mode-in-flight"
      ModeReturned -> "mode-returned"
      LaterInFlight -> "later-in-flight"
      LaterHandback -> "later-handback"
      RegistrationInFlight -> "registration-in-flight"
      RegistrationReturned -> "registration-returned"
      CleanupRequested -> "cleanup-requested"
      CleanupReturned -> "cleanup-returned"
