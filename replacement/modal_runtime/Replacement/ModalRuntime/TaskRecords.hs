{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | The primary kernel's task records as a segment captures them: the 120 56-byte records at
-- `0x4005ff0c` (task N at index N-1), the 120 40-byte creation records at `0x4005beac` they point
-- to at +8, and a window of the task-stack pool. A task's stack is the creation record's +0x14
-- base and +0x10 size, so a bank that moves the pool moves the extents these return.
module Replacement.ModalRuntime.TaskRecords
  ( TaskNumber (..)
  , TaskStack (..)
  , stackTop
  , TaskDefinition (..)
  , TaskTables
  , CapturedRead (..)
  , taskTableReads
  , taskRecordsBase
  , taskNodeAddress
  , readTaskDefinition
  , taskDefinitionsBase
  , taskStackWindow
  , capturedTables
  , taskDefinition
  , taskStack
  , stackBytes
  , parseDefinition
  ) where

import Control.Monad (unless)
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (showHex)

newtype TaskNumber = TaskNumber Int deriving (Eq, Ord, Show)

-- | `[stackBase, stackBase + stackSize)`.
data TaskStack = TaskStack {stackBase :: Word32, stackSize :: Word32} deriving (Eq, Show)

stackTop :: TaskStack -> Word32
stackTop stack = stackBase stack + stackSize stack

data TaskDefinition = TaskDefinition
  { definitionAddress :: Word32
  , definitionEntry :: Word32
  , definitionPriority :: Word32
  , definitionStack :: TaskStack
  , definitionTaskId :: Word32
  }
  deriving (Eq, Show)

-- | A segment read the trajectory declares: label, guest address and length.
data CapturedRead = CapturedRead {capturedLabel :: T.Text, capturedAddress :: Word32, capturedLength :: Int}
  deriving (Eq, Show)

taskRecordsBase, taskDefinitionsBase :: Word32
taskRecordsBase = 0x4005ff0c
taskDefinitionsBase = 0x4005beac

recordStride, definitionStride, taskCount :: Int
recordStride = 56
definitionStride = 40
taskCount = 120

-- | Covers tasks 1 and 33 with the stock pool and with the pool 0x1000 lower.
taskStackWindow :: CapturedRead
taskStackWindow = CapturedRead "task-stacks" 0x00a4a000 0x5000

-- | The reads a segment makes for 'capturedTables'.
taskTableReads :: [CapturedRead]
taskTableReads =
  [ CapturedRead "task-records" taskRecordsBase (taskCount * recordStride)
  , CapturedRead "task-definitions" taskDefinitionsBase (taskCount * definitionStride)
  , taskStackWindow ]

data TaskTables = TaskTables {tablesRecords :: B.ByteString, tablesDefinitions :: B.ByteString, tablesStacks :: B.ByteString}

-- | The segment's 'taskTableReads' by label.
capturedTables :: [(T.Text, B.ByteString)] -> Either String TaskTables
capturedTables reads_ = case mapM named taskTableReads of
  Right [records, definitions, stacks] -> Right (TaskTables records definitions stacks)
  Right _ -> Left "task table reads differ from their declaration"
  Left problem -> Left problem
 where
  named (CapturedRead label _ count) = case [bytes | (name, bytes) <- reads_, name == label] of
    [bytes] | B.length bytes == count -> Right bytes
    _ -> Left ("read " ++ T.unpack label ++ " is missing, repeated or short")

word :: B.ByteString -> Int -> Word32
word bytes offset = foldr (\index acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + index))) 0 [0 .. 3]

parseDefinition :: Word32 -> B.ByteString -> Either String TaskDefinition
parseDefinition address bytes = do
  unless (B.length bytes == definitionStride) (Left "a task creation record is 40 bytes")
  pure (TaskDefinition address (word bytes 8) (word bytes 12) (TaskStack (word bytes 20) (word bytes 16)) (word bytes 32))

taskNodeAddress :: TaskNumber -> Either String Word32
taskNodeAddress (TaskNumber number) = do
  unless (number >= 1 && number <= taskCount) (Left ("task " ++ show number ++ " has no record"))
  pure (taskRecordsBase + fromIntegral ((number - 1) * recordStride))

definitionOffset :: TaskNumber -> Word32 -> Either String Int
definitionOffset (TaskNumber number) pointer = do
  let offset = toInteger pointer - toInteger taskDefinitionsBase
  unless (offset >= 0 && offset < toInteger (taskCount * definitionStride) && offset `mod` toInteger definitionStride == 0)
    (Left ("task " ++ show number ++ "'s record points at 0x" ++ showHex pointer ", not a creation record"))
  pure (fromInteger offset)

-- | Task N's creation record, through its task record's +8 pointer.
taskDefinition :: TaskNumber -> TaskTables -> Either String TaskDefinition
taskDefinition number tables = do
  node <- taskNodeAddress number
  let pointer = word (tablesRecords tables) (fromIntegral (node - taskRecordsBase) + 8)
  offset <- definitionOffset number pointer
  parseDefinition pointer (B.take definitionStride (B.drop offset (tablesDefinitions tables)))

readTaskDefinition :: Monad m => (Word32 -> Int -> m B.ByteString) -> TaskNumber -> m (Either String TaskDefinition)
readTaskDefinition fetch number = case taskNodeAddress number of
  Left problem -> pure (Left problem)
  Right node -> do
    pointerBytes <- fetch (node + 8) 4
    if B.length pointerBytes /= 4 then pure (Left "task creation record pointer is truncated") else do
      let pointer = word pointerBytes 0
      case definitionOffset number pointer of
        Left problem -> pure (Left problem)
        Right _ -> parseDefinition pointer <$> fetch pointer definitionStride

taskStack :: TaskNumber -> TaskTables -> Either String TaskStack
taskStack number tables = definitionStack <$> taskDefinition number tables

-- | The stack's bytes from the captured window.
stackBytes :: TaskStack -> TaskTables -> Either String B.ByteString
stackBytes stack tables = do
  let CapturedRead _ low count = taskStackWindow
      offset = toInteger (stackBase stack) - toInteger low
  unless (offset >= 0 && offset + toInteger (stackSize stack) <= toInteger count)
    (Left ("the stack [0x" ++ showHex (stackBase stack) ", 0x" ++ showHex (stackTop stack) ") lies outside the captured window"))
  pure (B.take (fromIntegral (stackSize stack)) (B.drop (fromInteger offset) (tablesStacks tables)))
