{-# LANGUAGE OverloadedStrings #-}
module Task60Publication (Copies(..), decodeColdTask60, decodePostedTask60) where

import Control.Monad (unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits (shiftL)
import qualified Data.ByteString as B
import Data.List (sortOn)
import Data.Maybe (catMaybes)
import Data.Word (Word32, Word64)
import Replacement.Trace.Layout qualified as T

data Copies = Copies B.ByteString B.ByteString

data Span = Envelopes | Publications | Latches | DeadlineCalls deriving (Show)
data Command = Image5 | FixedBlock | Selected | Plain | Region | Section3 | Initialize | RegisterCompletion | Auxiliary
  deriving (Enum, Bounded, Eq, Show)
newtype RequestId = RequestId Word32 deriving (Eq, Ord)
newtype Deadline = Deadline Word64 deriving (Eq, Ord)
newtype Argument = Argument Word32
data Callback = NoCallback | Image5Arrival deriving (Eq)
data Published = Published Command RequestId Deadline Callback Argument

data Refusal = WrongExtent Span | AliasMismatch Span | WrongDeadlineCount Word32
  | UnexpectedEmptySlot Command | WrongEnvelope Command | WrongPublication Command | ReversedDeadlines
  deriving (Show)

matched :: Span -> Int -> Copies -> Either Refusal B.ByteString
matched spanName bytes (Copies a b) = do
  unless (B.length a == bytes && B.length b == bytes) (Left (WrongExtent spanName))
  unless (a == b) (Left (AliasMismatch spanName))
  pure a

expected :: Command -> Maybe (RequestId, Callback, Argument)
expected command = case command of
  Image5 -> issue 1 Image5Arrival 0
  FixedBlock -> Nothing
  Selected -> issue 4 NoCallback 2
  Plain -> issue 8 NoCallback 3
  Region -> issue 5 NoCallback 1
  Section3 -> issue 6 NoCallback 5
  Initialize -> issue 7 NoCallback 0
  RegisterCompletion -> issue 3 NoCallback 0
  Auxiliary -> issue 2 NoCallback 0
  where issue ident callback argument = Just (RequestId ident, callback, Argument argument)

callbackWord :: Callback -> Word32
callbackWord NoCallback = 0
callbackWord Image5Arrival = 0x73c56c

publication :: B.ByteString -> B.ByteString -> Maybe B.ByteString -> Command -> Either Refusal (Maybe Published)
publication envelopes ids latches command =
  let slot = fromEnum command
      envelope = B.take 24 (B.drop (slot * 24) envelopes)
      word = T.word32At envelope
      rawId = T.word32At ids (slot * 4)
      latchIs value = maybe True (\bytes -> T.word32At bytes (slot * 4) == value) latches
      deadline = fromIntegral (word 8) + (fromIntegral (word 12) `shiftL` 32) :: Word64
  in case expected command of
    Nothing -> do
      unless (B.all (== 0) envelope && rawId == 0 && latchIs 0) (Left (UnexpectedEmptySlot command))
      pure Nothing
    Just (ident@(RequestId expectedId), callback, argument@(Argument rawArgument)) -> do
      unless (word 0 == 1 && word 4 == expectedId && deadline > 0 && deadline < maxBound
        && word 16 == callbackWord callback && word 20 == rawArgument) (Left (WrongEnvelope command))
      unless (rawId == expectedId && latchIs 1) (Left (WrongPublication command))
      pure (Just (Published command ident (Deadline deadline) callback argument))

decodeColdTask60 :: Copies -> Copies -> Copies -> Copies -> Either Refusal Value
decodeColdTask60 envelopeCopies idCopies latchCopies deadlineCopies = do
  envelopes <- matched Envelopes 216 envelopeCopies
  ids <- matched Publications 36 idCopies
  latches <- matched Latches 36 latchCopies
  deadlineCalls <- T.word32At <$> matched DeadlineCalls 4 deadlineCopies <*> pure 0
  unless (deadlineCalls == 8) (Left (WrongDeadlineCount deadlineCalls))
  published <- decodePublications envelopes ids (Just latches)
  pure (object ["deadline_calls" .= deadlineCalls, "publications" .= published])

decodePostedTask60 :: B.ByteString -> B.ByteString -> Either Refusal Value
decodePostedTask60 envelopes ids =
  object . pure . ("publications" .=) <$> decodePublications envelopes ids Nothing

decodePublications :: B.ByteString -> B.ByteString -> Maybe B.ByteString -> Either Refusal [Value]
decodePublications envelopes ids latches = do
  unless (B.length envelopes == 216) (Left (WrongExtent Envelopes))
  unless (B.length ids == 36) (Left (WrongExtent Publications))
  published <- sortOn requestId . catMaybes <$> mapM (publication envelopes ids latches) [minBound..maxBound]
  let deadlines = map requestDeadline published
  unless (and (zipWith (<=) deadlines (drop 1 deadlines))) (Left ReversedDeadlines)
  pure (map value published)
  where
    requestId (Published _ ident _ _ _) = ident
    requestDeadline (Published _ _ deadline _ _) = deadline
    value (Published command (RequestId ident) (Deadline deadline) callback (Argument argument)) = object
      ["kind" .= fromEnum command, "request_id" .= ident, "deadline_count" .= deadline,
       "callback" .= callbackWord callback, "argument" .= argument]
