{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits (complement)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.BoundaryReceipt

wordsLE :: [Word32] -> B.ByteString
wordsLE = B.concat . map U.putWord32

capture :: Word32 -> [(Int, Word32)] -> B.ByteString
capture sequenceWord values = wordsLE
  ([0x32425452, sequenceWord] ++ concatMap (pair . (`lookup` values)) [0 .. 4] ++ ticks ++ [0, 0, 0, sequenceWord])
  where
    pair Nothing = [0, 0]
    pair (Just raw) = [raw, complement raw]
    ticks = concat (zipWith (\boundary raw -> pair (if sequenceWord >= boundary then Just raw else Nothing))
      [6 .. 13] [maxBound, 0, 11, 12, 13, 14, 15, 16])

patchWord :: Int -> Word32 -> B.ByteString -> B.ByteString
patchWord n raw bytes = B.take (4*n) bytes <> U.putWord32 raw <> B.drop (4*n+4) bytes

check :: (Eq a, Show a) => String -> a -> a -> IO ()
check label expected actual = unless (actual == expected) $
  fail (label ++ ": expected " ++ show expected ++ ", got " ++ show actual)

paired :: B.ByteString -> Either Refusal Receipt
paired bytes = observedReceipt <$> timed bytes

timed :: B.ByteString -> Either Refusal TimedReceipt
timed bytes = decodeBoundary bytes bytes

main :: IO ()
main = do
  let later = [(1, 2)]
      registered = later ++ [(2, 0), (3, 30001)]
      requested = capture 12 registered
  check "stall before selected calls" (Right (Receipt Entered Nothing ModeAbsent SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 1 []))
  check "initializers can stall before returning" (Right [CheckingInitA, CheckingInitB])
    (traverse (fmap phase . paired . (`capture` [])) [2, 4])
  check "refused init A leaves mode absent" (Right (Receipt InitARefused (Just (-7)) ModeAbsent SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 3 [(0, 0xfffffff9)]))
  check "refused init B leaves mode absent" (Right (Receipt InitBRefused (Just 7) ModeAbsent SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 5 [(0, 7)]))
  check "mode in flight is not zero" (Right (Receipt ModeInFlight Nothing ModePending SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 6 []))
  check "actual zero mode does not submit" (Right (Receipt ModeReturned Nothing AlternateMode SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 7 [(1, 0)]))
  check "mode result before submission" (Right (Receipt ModeReturned Nothing (LaterMode 2) SubmissionAbsent RegistrationAbsent CleanupAbsent))
    (paired (capture 7 later))
  check "submission has no handback while stalled" (Right (Receipt LaterInFlight Nothing (LaterMode 2) SubmissionPending RegistrationAbsent CleanupAbsent))
    (paired (capture 8 later))
  let submitted = Receipt LaterHandback Nothing (LaterMode 2) SubmissionHandback RegistrationAbsent CleanupAbsent
  check "void handback is not a status" (Right submitted) (paired (capture 9 later))
  let tickPair :: Maybe Word32 -> Maybe Word32 -> Value
      tickPair entry handback = object ["entry_tick" .= entry, "return_tick" .= handback]
  check "void handback JSON has ticks but no raw status" (Right (object
    ["sequence" .= (9 :: Int), "phase" .= ("later-handback" :: String), "init_refusal_raw_status" .= (Nothing :: Maybe Int),
     "clock" .= ("core0-kernel-tick" :: String),
     "ticks" .= object ["mode" .= tickPair (Just maxBound) (Just 0), "later_submission" .= tickPair (Just 11) (Just 12),
        "registration" .= tickPair Nothing Nothing, "cleanup" .= tickPair Nothing Nothing],
     "mode" .= object ["state" .= ("later" :: String), "raw_result" .= (2 :: Word32)],
     "later_submission" .= object ["state" .= ("handback" :: String)],
     "registration" .= object ["state" .= ("absent" :: String)], "cleanup" .= object ["state" .= ("absent" :: String)]]))
    (receiptValue <$> timed (capture 9 later))
  check "registration may stall without a token" (Right (Receipt RegistrationInFlight Nothing (LaterMode 2) SubmissionHandback RegistrationPending CleanupAbsent))
    (paired (capture 10 later))
  check "registration can refuse after writing a token and still reach cleanup"
    (Right (Receipt CleanupRequested Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn (-9) 30001) CleanupPending))
    (paired (capture 12 (later ++ [(2, 0xfffffff7), (3, 30001)])))
  check "registration refusal retains the token sentinel"
    (Right (Receipt RegistrationReturned Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn (-34) 0xffffffff) CleanupAbsent))
    (paired (capture 11 (later ++ [(2, 0xffffffde), (3, 0xffffffff)])))
  check "returned registration status and token before cleanup" (Right (Receipt RegistrationReturned Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn 0 30001) CleanupAbsent))
    (paired (capture 11 registered))
  check "cleanup request has no return" (Right (Receipt CleanupRequested Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn 0 30001) CleanupPending))
    (paired requested)
  check "cleanup returns raw signed status" (Right (Receipt CleanupReturned Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn 0 30001) (CleanupHandback (-2))))
    (paired (capture 13 (registered ++ [(4, 0xfffffffe)])))
  let reached entry handback = CallTicks (Just (Tick entry)) (Just (Tick handback))
      pending entry = CallTicks (Just (Tick entry)) Nothing
      absent = CallTicks Nothing Nothing
      bounds result = [modeTicks result, submissionTicks result, registrationTicks result, cleanupTicks result]
  check "mode in flight has no return tick" (Right [pending maxBound, absent, absent, absent])
    (bounds <$> timed (capture 6 []))
  check "alternate mode records zero after wrap without later ticks" (Right [reached maxBound 0, absent, absent, absent])
    (bounds <$> timed (capture 7 [(1, 0)]))
  check "later submission stall preserves entry tick only" (Right [reached maxBound 0, pending 11, absent, absent])
    (bounds <$> timed (capture 8 later))
  check "registration stall preserves entry tick only" (Right [reached maxBound 0, reached 11 12, pending 13, absent])
    (bounds <$> timed (capture 10 later))
  check "refused registration and requested cleanup retain their boundary ticks"
    (Right [reached maxBound 0, reached 11 12, reached 13 14, pending 15])
    (bounds <$> timed (capture 12 (later ++ [(2, 1), (3, 0xffffffff)])))
  check "cleanup handback adds the last raw tick" (Right [reached maxBound 0, reached 11 12, reached 13 14, reached 15 16])
    (bounds <$> timed (capture 13 (registered ++ [(4, 0xfffffffe)])))
  check "stale staged record" (Left Uncommitted) (paired initialReceipt)
  check "stale older alias" (Left Unpaired) (decodeBoundary requested (capture 11 registered))
  check "short capture" (Left WrongExtent) (paired (B.take 127 requested))
  check "legacy milestone is not this schema" (Left WrongSchema) (paired (wordsLE (12 : 1 : replicate 30 0)))
  check "old untimed boundary record cannot stand in for a timed receipt" (Left WrongExtent)
    (paired (wordsLE (0x31425452 : replicate 15 0)))
  check "intent ahead of commit" (Left Uncommitted) (paired (patchWord 1 13 requested))
  check "commit and intent agree but cleanup payload tore" (Left WrongPayload)
    (paired (patchWord 10 0 (patchWord 11 0 (capture 13 (registered ++ [(4, 0xfffffffe)])))))
  check "zero tick without complement is missing" (Left WrongPayload) (timed (patchWord 15 0 (capture 7 later)))
  check "torn entry tick with intact sequence" (Left WrongPayload) (timed (patchWord 12 42 requested))
  check "coherent future tick under a stale phase" (Left WrongPayload)
    (timed (patchWord 27 0xffffffef (patchWord 26 16 requested)))
  check "matching aliases with a torn token word" (Left WrongPayload) (paired (patchWord 8 30002 requested))
  check "old sequence with future status words" (Left WrongPayload) (paired (capture 10 registered))
  check "refusal without token sample" (Left WrongPayload) (paired (capture 11 (later ++ [(2, 1)])))
  check "zero status cannot stand in for a missing token" (Left WrongPayload) (paired (capture 11 (later ++ [(2, 0)])))
  check "alternate mode cannot submit" (Left WrongPayload) (paired (capture 8 [(1, 0)]))
  check "unknown commit value" (Left WrongSequence) (paired (capture 14 registered))
