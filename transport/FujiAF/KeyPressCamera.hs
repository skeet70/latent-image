-- | The in-process X-M1 1.50 camera press-key rehearses and is tested against:
-- RAM, the query callback slot, the request-buffer bootstrap window and the
-- stock key_release_event and key_release_notification paths behind it,
-- answering each transfer as the body does.
module FujiAF.KeyPressCamera
  ( KeyCameraState(..), stockKeyCameraState
  , StockSideEffect(..), KeyEventCamera(..), newKeyEventCamera
  , outputDescriptorAtRest
  ) where

import Control.Monad (forM_, unless, when)
import Data.Bits ((.&.), (.|.), shiftL, shiftR, testBit)
import Data.IORef
import qualified Data.Map.Strict as Map
import Data.Word (Word8, Word32, Word64)
import FujiAF.KeyPress
import FujiAF.RamPush (Address(..), WordValue(..), bootstrapAddress, callbackSlotAddress, callbackStockWord, callbackTableAddress, callbackTablePointerAddress, queryOutputAddress)
import FujiAF.Transport
import qualified FujiAF.Broker as P

data KeyCameraState = KeyCameraState
  { cameraNotificationSink :: Word32
  , cameraNotificationRouter :: Word32
  -- | The CP14 identity the bootstrap reads while running for each code.
  , cameraIdentity :: InputCode -> Word32
  , cameraPublicationStatus :: InputCode -> Word32
  -- | Codes whose bootstrap query, after the bootstrap ran, is answered with
  -- zero bytes in place of the generic callback reply.
  , cameraReplyFault :: InputCode -> Bool
  -- | Callback-slot words whose write the camera answers with a zero count
  -- without storing them.
  , cameraRefusedSlotWord :: Word32 -> Bool
  -- | RAM written over the stock contents before the run, as an installed
  -- RAM push leaves it.
  , cameraRam :: [(Word32, [Word8])]
  }

-- | A body past syscont startup on CPU0 whose message pool accepts every event.
stockKeyCameraState :: KeyCameraState
stockKeyCameraState = KeyCameraState keyNotificationDispatcher deviceNotificationRouter (const 0x4003) (const 0) (const False) (const False) []

-- | What key_release_event does besides notifying, for the codes that take
-- those branches at 0x006a1c70..0x006a1d60.
data StockSideEffect = S1RecordStable | StorageAbort | PowerSourceUpdate deriving (Eq, Show)

data KeyEventCamera = KeyEventCamera
  { keyCameraApi :: UsbApi
  -- | Codes channel 1 received from the device-notification router, with the
  -- clock reading at their publication.
  , keyCameraPublished :: IORef [(InputCode, Word64)]
  -- | Codes key_release_event was entered with.
  , keyCameraEntered :: IORef [InputCode]
  -- | Codes the bootstrap passed to key_release_notification directly.
  , keyCameraNotified :: IORef [InputCode]
  , keyCameraSideEffects :: IORef [StockSideEffect]
  , keyCameraMemory :: IORef (Map.Map Word32 Word8)
  -- | Function-3 RAM writes the camera accepted.
  , keyCameraWrites :: IORef Int
  }

outputDescriptorAtRest :: [Word8]
outputDescriptorAtRest = concatMap word32le [0x4b2ece00, 0x00100000]

-- | The reviewed allocator bootstrap's words other than word 3, the CPU0
-- test, and its BLEQ at word 4.
allocatorShape :: [(Int, Word32)]
allocatorShape = [(0,0xe92d4032),(1,0xe1a05001),(2,0xee124e10),(5,0xe8850011),(6,0xe3a00002),(7,0xe8bd8032)]

-- | `tst r4, #0x1000` and `ands r1, r4, #0x1000`; the second leaves r1 = 0
-- on CPU0.
cpu0Test, cpu0TestClearingR1 :: Word32
cpu0Test = 0xe3140a01
cpu0TestClearingR1 = 0xe2141a01

data Pending = Open | Close | Identity | Config | ReadMem Word32 Int | WriteMem Word32 Int | Query deriving (Eq, Show)

newKeyEventCamera :: KeyCameraState -> IO Word64 -> IO KeyEventCamera
newKeyEventCamera state now = do
  memory <- newIORef Map.empty
  let store :: Word32 -> [Word8] -> IO ()
      store address bytes = modifyIORef' memory $ \contents ->
        foldl (\updated (offset,byte) -> Map.insert (address+fromIntegral offset) byte updated) contents (zip [0::Int ..] bytes)
      load :: Word32 -> Int -> IO [Word8]
      load address count = do
        contents <- readIORef memory
        pure [Map.findWithDefault 0 (address+fromIntegral offset) contents | offset <- [0..count-1]]
      storeWord address value = store address (word32le value)
  storeWord (unAddress callbackTablePointerAddress) (unAddress callbackTableAddress)
  storeWord (unAddress callbackSlotAddress) (unWordValue callbackStockWord)
  storeWord (unAddress keyNotificationSink) (cameraNotificationSink state)
  storeWord (unAddress deviceNotificationCallback) (cameraNotificationRouter state)
  store (unAddress queryOutputAddress) outputDescriptorAtRest
  forM_ keyPathEntries $ \(KeyPathEntry _ (Address address) (first, second)) -> store address (word32le first ++ word32le second)
  forM_ (cameraRam state) (uncurry store)
  pending <- newIORef Open
  published <- newIORef []
  entered <- newIORef []
  notified <- newIORef []
  effects <- newIORef []
  writes <- newIORef 0
  s1Stable <- newIORef False
  faultReply <- newIORef False
  let notify code = do
        let delivered = cameraNotificationSink state == keyNotificationDispatcher && cameraNotificationRouter state == deviceNotificationRouter
            status = if delivered then cameraPublicationStatus state code else 0
        when (delivered && status == 0) $ do
          tick <- now
          modifyIORef' published (++[(code,tick)])
        pure status
      keyReleaseEvent code@(InputCode word) = do
        modifyIORef' entered (++[code])
        if word .&. 0xff3f == 0 then pure 0 else do
          stable <- readIORef s1Stable
          when (word == 8 && not stable) $ do
            _ <- notify (InputCode 7)
            writeIORef s1Stable True
            modifyIORef' effects (++[S1RecordStable])
          when (word `elem` [0x11,0x210,0x91]) (modifyIORef' effects (++[StorageAbort]))
          when (word `elem` [0xf,0x8f] || word .&. 0xff00 == 0x600) (modifyIORef' effects (++[PowerSourceUpdate]))
          notify code
      runBootstrap tag = do
        window <- load (unAddress bootstrapAddress) 32
        let words' = [u32 (4*index) window | index <- [0..7]]
            branch = words' !! 4
            target = 0x01469b30 + 8 + signExtend24 (branch .&. 0x00ffffff) `shiftL` 2
        unless (and [words' !! index == word | (index,word) <- allocatorShape] && (words' !! 3) `elem` [cpu0Test, cpu0TestClearingR1]
                && branch .&. 0xff000000 == 0x0b000000)
          (P.reject ("camera model: request buffer holds no allocator-shaped bootstrap: "++P.hexBytes window))
        let identity = cameraIdentity state (InputCode tag)
        result <- if testBit identity 12 then pure tag
          else if target == unAddress keyEventEntry then keyReleaseEvent (InputCode tag)
          else if target == unAddress keyNotificationEntry && words' !! 3 == cpu0TestClearingR1 then do
            modifyIORef' notified (++[InputCode tag])
            notify (InputCode tag)
          else P.reject ("camera model has no function at "++show target++" for word 3 "++P.hexBytes (word32le (words' !! 3)))
        store (unAddress queryOutputAddress) (word32le result ++ word32le identity)
        writeIORef faultReply (cameraReplyFault state (InputCode tag))
      parse frame
        | frame == P.identityPacket = Identity
        | length frame == 36 && u32 0 frame == 0x1a0002 = Config
        | length frame `elem` [36, 0xa4] && u32 0 frame == 0x200001 && u32 16 frame == 2 = ReadMem (u32 28 frame) (fromIntegral (u32 32 frame))
        | length frame >= 36 && u32 0 frame == 0x200001 && u32 16 frame == 3 = WriteMem (u32 28 frame) (fromIntegral (u32 32 frame))
        | length frame >= 32 && u32 0 frame == 0x450006 = Query
        | otherwise = error ("camera model: unknown frame "++P.hexBytes frame)
      request frame = case parse frame of
        WriteMem address count
          | address == unAddress callbackSlotAddress && count == 4 && cameraRefusedSlotWord state (u32 36 frame) ->
              writeIORef pending (WriteMem address 0)
          | otherwise -> do
              store address (take count (drop 36 frame))
              modifyIORef' writes (+1)
              writeIORef pending (WriteMem address count)
        Query -> do
          slot <- u32 0 <$> load (unAddress callbackSlotAddress) 4
          when (slot == unAddress bootstrapAddress) (runBootstrap (u32 16 frame))
          writeIORef pending Query
        other -> writeIORef pending other
      reply count = readIORef pending >>= \kind -> case kind of
        Open -> pure [0x61,0x2b,0,0,0,0,1,0]
        Close -> pure [0,0]
        Identity -> pure ([0,0,0x15,0] ++ replicate 12 0 ++ [88,0,45,0,77,0,49,0] ++ replicate 104 0)
        Config -> pure (concatMap word32le [0x1a0002,0,0,0,2,1,0,0,256] ++ [if index == 0xf7 then 1 else 0 | index <- [0..255::Int]])
        ReadMem address bytes -> (concatMap word32le [0x200001,0,0,0,2,0,0,address,fromIntegral bytes] ++) <$> load address bytes
        WriteMem address bytes -> pure (concatMap word32le [0x200001,0,0,0,3,0,0,address,fromIntegral bytes])
        Query -> do
          slot <- u32 0 <$> load (unAddress callbackSlotAddress) 4
          faulted <- readIORef faultReply
          writeIORef faultReply False
          pure (take count (if slot == unAddress bootstrapAddress && not faulted then concatMap word32le [0x00450006,1,0xffff] ++ repeat 0 else repeat 0))
      transfer packet _ = case packet of
        P.ControlWrite _ _ _ _ bytes -> do
          case bytes of
            0xc0:_ -> writeIORef pending Open
            0xc4:_ -> writeIORef pending Close
            _ -> pure ()
          pure (12,[])
        P.BulkOut _ frame -> do
          store (unAddress bootstrapAddress) (if length frame >= 0xa4 then take 32 (drop 0x84 frame) else replicate 32 0)
          request frame
          pure (length frame,[])
        P.BulkIn _ count -> do
          bytes <- reply count
          unless (length bytes == count) (P.reject "camera model reply length differs from the requested count")
          pure (count,bytes)
        P.ControlRead {} -> P.reject "control read to the stock camera model"
      api = UsbApi (\_ -> pure ()) (\_ -> pure [Candidate "001:2.3" 0x04cb 0xff80 (Descriptors 1 0 0 255 0 0 0x81 2 512 512 0 1 [])])
        (\_ _ -> pure ()) (\_ _ -> pure ()) transfer (\_ _ -> pure ()) (\_ -> pure ()) (\_ -> pure ())
  pure (KeyEventCamera api published entered notified effects memory writes)

signExtend24 :: Word32 -> Word32
signExtend24 value = if testBit value 23 then value .|. 0xff000000 else value

u32 :: Int -> [Word8] -> Word32
u32 offset bytes = sum [fromIntegral byte * 256^index | (index,byte) <- zip [0..3::Int] (take 4 (drop offset bytes))]

word32le :: Word32 -> [Word8]
word32le value = [fromIntegral (value `shiftR` shift) | shift <- [0,8,16,24]]
