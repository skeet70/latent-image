{-# LANGUAGE OverloadedStrings #-}
module Replacement.RootTask.Rtb4GuardReceipt
  ( Core(..), Chunk(..), Window(..), WindowRole(..), Samples, Receipt
  , Refusal(..), Slot(..), Admission(..), readWindows, samplesFromReads, decode, normalBoot, receiptValue
  ) where

import Control.Monad (foldM, unless, when, zipWithM_)
import Data.Aeson (Value, object, (.=))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.RootTask.RtbWire (word)

data Core = Core0 | Core1 deriving (Eq, Show)
data Chunk = FirstChunk | SecondChunk | FinalChunk deriving (Eq, Show)
data WindowRole = Open Core | Payload Core Chunk | Close Core deriving (Eq, Show)

data Window = Window
  { windowAddress :: Word32
  , windowLength :: Int
  , windowRole :: WindowRole
  } deriving (Eq, Show)

chunkBytes :: Int
chunkBytes = 240

readWindows :: [Window]
readWindows = map open cores ++ concatMap payload cores ++ map close cores
  where
    cores = [Core0, Core1]
    base Core0 = 0x40acf000
    base Core1 = 0x40acf200
    open core = Window (base core) 4 (Open core)
    close core = Window (base core + 4) 4 (Close core)
    payload core =
      [ Window (base core + 8) chunkBytes (Payload core FirstChunk)
      , Window (base core + 8 + fromIntegral chunkBytes) chunkBytes (Payload core SecondChunk)
      , Window (base core + 8 + fromIntegral (2 * chunkBytes)) 24 (Payload core FinalChunk)
      ]

data LaneSamples = LaneSamples
  { opening :: !B.ByteString
  , firstChunk :: !B.ByteString
  , secondChunk :: !B.ByteString
  , finalChunk :: !B.ByteString
  , closing :: !B.ByteString
  }

data Samples = Samples !LaneSamples !LaneSamples

samplesFromReads :: [B.ByteString] -> Either Refusal Samples
samplesFromReads samples = case samples of
  [open0, open1, first0, second0, final0, first1, second1, final1, close0, close1] -> do
    zipWithM_ checkExtent readWindows samples
    pure (Samples (LaneSamples open0 first0 second0 final0 close0)
                  (LaneSamples open1 first1 second1 final1 close1))
  _ -> Left WrongSampleCount
  where
    checkExtent window bytes = unless (B.length bytes == windowLength window)
      (Left (WrongExtent (windowRole window)))

newtype Slot = Slot Int deriving (Eq, Show)
newtype Site = Site Word32
newtype CallerLR = CallerLR Word32 deriving (Eq)
newtype RawStatus = RawStatus Word32

data Disposition = Refused | Forwarded deriving (Show)
data Arguments = NandExtent !Word32 !Word32 | BackupArguments !BackupTuple

data BackupTuple = BackupTuple !Word32 !Word32 !Word32 deriving (Eq)
data Admission = RootPostWrite | MaskedWrite6a5b34 | MaskedWrite69d0c0 deriving (Eq, Show)

data Record = Record
  { recordSlot :: !Slot
  , site :: !Site
  , disposition :: !Disposition
  , callerLR :: !CallerLR
  , rawStatus :: !RawStatus
  , arguments :: !Arguments
  }

data Lane = Lane !Core !Word32 [Record]
data Receipt = Receipt !Lane !Lane

data Refusal
  = WrongSampleCount
  | WrongExtent WindowRole
  | IncoherentGeneration Core
  | OddGeneration Core
  | Overflow Core
  | LaneFlags Core Word32
  | DirtyUnused Core
  | MalformedRecord Core Slot
  | UntrustedIssuer Core Slot
  | ShutdownObserved Core Slot
  | UnknownApproval Core Slot
  | SuppressedApproval Core Slot Admission
  | DuplicateApproval Admission
  | MissingApproval Admission
  deriving (Eq, Show)

-- | Bookends establish coherence only within each sampled lane.
decode :: Samples -> Either Refusal Receipt
decode (Samples samples0 samples1) = do
  lane0 <- decodeLane Core0 samples0
  lane1 <- decodeLane Core1 samples1
  admitted <- checkLane [] lane0 >>= (`checkLane` lane1)
  mapM_ (\approval -> unless (approval `elem` admitted) (Left (MissingApproval approval)))
    [RootPostWrite, MaskedWrite6a5b34, MaskedWrite69d0c0]
  pure (Receipt lane0 lane1)

recordBytes, payloadHeaderBytes, recordCapacity :: Int
recordBytes = 32
payloadHeaderBytes = 8
recordCapacity = 15

decodeLane :: Core -> LaneSamples -> Either Refusal Lane
decodeLane core samples = do
  let generation = word (opening samples) 0
      embedded = word (firstChunk samples) 0
      flags = word (firstChunk samples) 1
  unless (generation == embedded && generation == word (closing samples) 0)
    (Left (IncoherentGeneration core))
  when (odd generation) (Left (OddGeneration core))
  when (generation > fromIntegral (2 * recordCapacity)) (Left (Overflow core))
  unless (flags == 0) (Left (LaneFlags core flags))
  let count = fromIntegral (generation `div` 2)
      used = payloadHeaderBytes + recordBytes * count
  unless (allZeroFrom used samples) (Left (DirtyUnused core))
  Lane core generation <$> traverse (decodeRecord core samples . Slot) [0 .. count - 1]

allZeroFrom :: Int -> LaneSamples -> Bool
allZeroFrom used samples =
  B.all (== 0) (B.drop used (firstChunk samples))
    && B.all (== 0) (B.drop (used - chunkBytes) (secondChunk samples))
    && B.all (== 0) (B.drop (used - 2 * chunkBytes) (finalChunk samples))

payloadWord :: LaneSamples -> Int -> Word32
payloadWord samples index
  | index < wordsPerChunk = word (firstChunk samples) index
  | index < 2 * wordsPerChunk = word (secondChunk samples) (index - wordsPerChunk)
  | otherwise = word (finalChunk samples) (index - 2 * wordsPerChunk)
  where
    wordsPerChunk = chunkBytes `div` 4

decodeRecord :: Core -> LaneSamples -> Slot -> Either Refusal Record
decodeRecord core samples slot@(Slot index) = do
  let w i = payloadWord samples ((payloadHeaderBytes + recordBytes * index) `div` 4 + i)
      code = w 0
      lr = CallerLR (w 2)
      status = w 3
      arg0 = w 4
      arg1 = w 5
      arg2 = w 6
      malformed = Left (MalformedRecord core slot)
      record disp args = Record slot (Site code) disp lr (RawStatus status) args
  when (code >= 0x390 && code <= 0x394 && status == 11) (Left (UntrustedIssuer core slot))
  unless (w 7 == 0) malformed
  case (code, w 1, status) of
    (0x395, 1, 0) -> pure (record Refused (BackupArguments (BackupTuple arg0 arg1 arg2)))
    (0x395, 2, 0x80000000) -> pure (record Forwarded (BackupArguments (BackupTuple arg0 arg1 arg2)))
    (_, 1, 0xffffff01) | code >= 0x384 && code <= 0x38f && arg2 == 0 ->
      pure (record Refused (NandExtent arg0 arg1))
    _ -> malformed

backupAdmission :: BackupTuple -> CallerLR -> Maybe Admission
backupAdmission (BackupTuple 0x22 0 0) (CallerLR 0xaca62c) = Just RootPostWrite
backupAdmission (BackupTuple 7 0 1) (CallerLR 0x6a5b34) = Just MaskedWrite6a5b34
backupAdmission (BackupTuple 7 0 1) (CallerLR 0x69d0c0) = Just MaskedWrite69d0c0
backupAdmission _ _ = Nothing

checkLane :: [Admission] -> Lane -> Either Refusal [Admission]
checkLane initial (Lane core _ records) = foldM checkRecord initial records
  where
    checkRecord seen row = case arguments row of
      BackupArguments tuple
        | tuple == BackupTuple 5 0xf0 0 && callerLR row == CallerLR 0x6a5c90 ->
            Left (ShutdownObserved core (recordSlot row))
        | otherwise -> case (disposition row, backupAdmission tuple (callerLR row)) of
            (Refused, Nothing) -> Right seen
            (Refused, Just admission) -> Left (SuppressedApproval core (recordSlot row) admission)
            (Forwarded, Nothing) -> Left (UnknownApproval core (recordSlot row))
            (Forwarded, Just admission)
              | admission `elem` seen -> Left (DuplicateApproval admission)
              | otherwise -> Right (admission : seen)
      NandExtent _ _ -> Right seen

normalBoot :: Receipt -> Bool
normalBoot (Receipt (Lane Core0 _ records) (Lane Core1 0 [])) =
  traverse approval records == Just [RootPostWrite, MaskedWrite6a5b34, MaskedWrite69d0c0]
  where
    approval Record { disposition = Forwarded, arguments = BackupArguments tuple, callerLR = lr } =
      backupAdmission tuple lr
    approval _ = Nothing
normalBoot _ = False

receiptValue :: Receipt -> Value
receiptValue (Receipt lane0 lane1) = object
  [ "schema" .= ("RTB4Guard" :: String), "guard_abi_revision" .= (1 :: Int)
  , "scope" .= ("SampledPoint" :: String), "cross_core_order" .= ("Unobserved" :: String)
  , "lanes" .= [laneValue lane0, laneValue lane1]
  ]
  where
    laneValue (Lane core generation records) = object
      [ "core" .= (case core of Core0 -> 0 :: Int; Core1 -> 1)
      , "generation" .= generation, "records" .= map rowValue records
      ]
    rowValue row = object
      [ "slot" .= slot, "site" .= code, "disposition" .= show (disposition row), "raw_caller_lr" .= lr
      , "raw_status" .= status, "arguments" .= case arguments row of
          NandExtent offset bytes -> [offset, bytes, 0]
          BackupArguments (BackupTuple key value mode) -> [key, value, mode]
      ]
      where
        Slot slot = recordSlot row
        Site code = site row
        CallerLR lr = callerLR row
        RawStatus status = rawStatus row
