{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (object, (.=))
import Data.Bits (complement)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.BoundaryReceipt

wordsLE :: [Word32] -> B.ByteString
wordsLE = B.concat . map U.putWord32

capture :: Word32 -> [(Int, Word32)] -> B.ByteString
capture sequenceWord values = wordsLE
  ([0x31425452, sequenceWord] ++ concatMap sample [0 .. 4] ++ [0, 0, 0, sequenceWord])
  where
    sample field = case lookup field values of
      Nothing -> [0, 0]
      Just raw -> [raw, complement raw]

patchWord :: Int -> Word32 -> B.ByteString -> B.ByteString
patchWord n raw bytes = B.take (4*n) bytes <> U.putWord32 raw <> B.drop (4*n+4) bytes

check :: (Eq a, Show a) => String -> a -> a -> IO ()
check label expected actual = unless (actual == expected) $
  fail (label ++ ": expected " ++ show expected ++ ", got " ++ show actual)

paired :: B.ByteString -> Either Refusal Receipt
paired bytes = decodeBoundary bytes bytes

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
  check "void handback JSON has no raw status" (object
    ["sequence" .= (9 :: Int), "phase" .= ("later-handback" :: String), "init_refusal_raw_status" .= (Nothing :: Maybe Int),
     "mode" .= object ["state" .= ("later" :: String), "raw_result" .= (2 :: Word32)],
     "later_submission" .= object ["state" .= ("handback" :: String)],
     "registration" .= object ["state" .= ("absent" :: String)], "cleanup" .= object ["state" .= ("absent" :: String)]])
    (either (error . show) receiptValue (paired (capture 9 later)))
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
  check "stale staged record" (Left Uncommitted) (paired initialReceipt)
  check "stale older alias" (Left Unpaired) (decodeBoundary requested (capture 11 registered))
  check "short capture" (Left WrongExtent) (paired (B.take 63 requested))
  check "legacy milestone is not this schema" (Left WrongSchema) (paired (wordsLE (12 : 1 : replicate 14 0)))
  check "intent ahead of commit" (Left Uncommitted) (paired (patchWord 1 13 requested))
  check "commit and intent agree but cleanup payload tore" (Left WrongPayload) (paired (patchWord 1 13 (patchWord 15 13 requested)))
  check "matching aliases with a torn token word" (Left WrongPayload) (paired (patchWord 8 30002 requested))
  check "old sequence with future status words" (Left WrongPayload) (paired (capture 10 registered))
  check "refusal without token sample" (Left WrongPayload) (paired (capture 11 (later ++ [(2, 1)])))
  check "zero status cannot stand in for a missing token" (Left WrongPayload) (paired (capture 11 (later ++ [(2, 0)])))
  check "alternate mode cannot submit" (Left WrongPayload) (paired (capture 8 [(1, 0)]))
  check "unknown commit value" (Left WrongSequence) (paired (capture 14 registered))
